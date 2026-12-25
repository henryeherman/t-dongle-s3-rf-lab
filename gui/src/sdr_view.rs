//! High-resolution 2.4 GHz Hardware RF Spectrum Analyzer & SDR++-Style Waterfall view.

use std::collections::VecDeque;

use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};

use crate::tutor_overlay::UiRegions;
use crate::worker::UiCommand;

pub const SDR_DEFAULT_BINS: usize = 160;
pub const MAX_SDR_WF_ROWS: usize = 220;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SdrPalette {
    #[default]
    SdrPlusPlus,
    Inferno,
    Turbo,
    Plasma,
    Viridis,
}

impl SdrPalette {
    pub const ALL: [SdrPalette; 5] = [
        SdrPalette::SdrPlusPlus,
        SdrPalette::Inferno,
        SdrPalette::Turbo,
        SdrPalette::Plasma,
        SdrPalette::Viridis,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SdrPalette::SdrPlusPlus => "SDR++ Classic",
            SdrPalette::Inferno => "Inferno",
            SdrPalette::Turbo => "Turbo",
            SdrPalette::Plasma => "Plasma",
            SdrPalette::Viridis => "Viridis",
        }
    }

    pub fn color_rgb_norm(self, t: f32) -> [u8; 3] {
        let t = t.clamp(0.0, 1.0);
        match self {
            SdrPalette::SdrPlusPlus => {
                let stops: [(f32, [f32; 3]); 6] = [
                    (0.00, [0.0, 0.0, 28.0]),
                    (0.22, [0.0, 20.0, 160.0]),
                    (0.46, [0.0, 196.0, 255.0]),
                    (0.70, [255.0, 235.0, 0.0]),
                    (0.88, [255.0, 36.0, 0.0]),
                    (1.00, [255.0, 255.0, 255.0]),
                ];
                lerp_stops(&stops, t)
            }
            SdrPalette::Inferno => {
                let stops: [(f32, [f32; 3]); 5] = [
                    (0.00, [6.0, 6.0, 22.0]),
                    (0.26, [74.0, 18.0, 118.0]),
                    (0.54, [196.0, 52.0, 74.0]),
                    (0.80, [248.0, 148.0, 24.0]),
                    (1.00, [252.0, 250.0, 168.0]),
                ];
                lerp_stops(&stops, t)
            }
            SdrPalette::Turbo => {
                let stops: [(f32, [f32; 3]); 5] = [
                    (0.00, [18.0, 24.0, 70.0]),
                    (0.25, [32.0, 150.0, 232.0]),
                    (0.50, [68.0, 224.0, 128.0]),
                    (0.75, [248.0, 188.0, 36.0]),
                    (1.00, [235.0, 48.0, 36.0]),
                ];
                lerp_stops(&stops, t)
            }
            SdrPalette::Plasma => {
                let stops: [(f32, [f32; 3]); 5] = [
                    (0.00, [13.0, 8.0, 135.0]),
                    (0.30, [126.0, 3.0, 168.0]),
                    (0.58, [204.0, 71.0, 120.0]),
                    (0.82, [248.0, 149.0, 64.0]),
                    (1.00, [240.0, 249.0, 33.0]),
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

    pub fn color_rgb(self, dbm: f32, min_db: f32, max_db: f32) -> [u8; 3] {
        let span = (max_db - min_db).max(8.0);
        self.color_rgb_norm((dbm - min_db) / span)
    }

    pub fn color32(self, dbm: f32, min_db: f32, max_db: f32) -> Color32 {
        let [r, g, b] = self.color_rgb(dbm, min_db, max_db);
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
    W6,
    #[default]
    W16,
    W40,
    W90,
}

impl SdrAvgWindow {
    pub const ALL: [SdrAvgWindow; 5] = [
        SdrAvgWindow::Raw,
        SdrAvgWindow::W6,
        SdrAvgWindow::W16,
        SdrAvgWindow::W40,
        SdrAvgWindow::W90,
    ];

    pub fn sweeps(self) -> usize {
        match self {
            SdrAvgWindow::Raw => 1,
            SdrAvgWindow::W6 => 6,
            SdrAvgWindow::W16 => 16,
            SdrAvgWindow::W40 => 40,
            SdrAvgWindow::W90 => 90,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SdrAvgWindow::Raw => "Raw",
            SdrAvgWindow::W6 => "6",
            SdrAvgWindow::W16 => "16",
            SdrAvgWindow::W40 => "40",
            SdrAvgWindow::W90 => "90",
        }
    }
}

/// True RF linear-power (RMS) average in dBm over the newest `max_sweeps`.
fn rms_power_dbm(waterfall: &VecDeque<Vec<f32>>, bin: usize, max_sweeps: usize) -> f32 {
    let count = waterfall.len().min(max_sweeps);
    if count == 0 {
        return -100.0;
    }
    if count == 1 {
        return waterfall[0].get(bin).copied().unwrap_or(-100.0);
    }
    let mut sum_mw: f64 = 0.0;
    let mut n = 0usize;
    for row in waterfall.iter().take(count) {
        if let Some(&dbm) = row.get(bin) {
            sum_mw += 10.0_f64.powf(dbm as f64 / 10.0);
            n += 1;
        }
    }
    if n == 0 {
        return -100.0;
    }
    let mean_mw = (sum_mw / n as f64).max(1e-12);
    (10.0 * mean_mw.log10()).clamp(-100.0, -20.0) as f32
}

fn band_rms_dbm_mhz(bins: &[f32], start_khz: u32, step_khz: u32, lo_mhz: f32, hi_mhz: f32) -> f32 {
    let mut sum_mw: f64 = 0.0;
    let mut n = 0usize;
    for (i, &v) in bins.iter().enumerate() {
        let f_mhz = (start_khz as f64 + i as f64 * step_khz as f64) / 1000.0;
        if f_mhz >= lo_mhz as f64 && f_mhz <= hi_mhz as f64 {
            sum_mw += 10.0_f64.powf(v as f64 / 10.0);
            n += 1;
        }
    }
    if n == 0 {
        return -100.0;
    }
    (10.0 * (sum_mw / n as f64).max(1e-12).log10()).clamp(-100.0, -20.0) as f32
}

#[derive(Clone)]
pub struct SdrState {
    pub start_mhz: u16,
    pub start_khz: u32,
    pub step_khz: u32,
    pub rx_gain: u8,
    pub lcd_mode: u8,
    pub rbw_mode: u8,
    pub seq: u32,
    pub fps: f32,
    pub paused: bool,
    pub bins: Vec<f32>,
    pub avg_bins: Vec<f32>,
    pub peak_bins: Vec<f32>,
    pub peak_freq_mhz: u16,
    pub peak_freq_f32: f32,
    pub peak_dbm: i8,
    pub peak_dbm_f32: f32,
    pub floor_dbm: i8,
    pub floor_dbm_f32: f32,
    pub waterfall: VecDeque<Vec<f32>>,
    pub wf_seq: u64,
}

impl SdrState {
    pub fn span_mhz(&self) -> f32 {
        (self.bins.len().saturating_sub(1) as f32 * self.step_khz as f32) / 1000.0
    }
}

impl Default for SdrState {
    fn default() -> Self {
        Self {
            start_mhz: 2402,
            start_khz: 2_402_000,
            step_khz: 500,
            rx_gain: 60,
            lcd_mode: 0,
            rbw_mode: 0,
            seq: 0,
            fps: 0.0,
            paused: false,
            bins: vec![-100.0; SDR_DEFAULT_BINS],
            avg_bins: vec![-92.0; SDR_DEFAULT_BINS],
            peak_bins: vec![-100.0; SDR_DEFAULT_BINS],
            peak_freq_mhz: 2437,
            peak_freq_f32: 2437.0,
            peak_dbm: -100,
            peak_dbm_f32: -100.0,
            floor_dbm: -92,
            floor_dbm_f32: -92.0,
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
    pub min_db: f32,
    pub max_db: f32,
    pub auto_range_init: bool,
    pub wf_texture: Option<TextureHandle>,
    pub wf_tex_seq: u64,
    pub wf_tex_palette: SdrPalette,
    pub wf_tex_min_db: f32,
    pub wf_tex_max_db: f32,
    pub wf_tex_bins: usize,
    pub last_seq_smoothed: u32,
    pub disp_avg: Vec<f32>,
    pub disp_peak: Vec<f32>,
    pub disp_initialized: bool,
}

impl Default for SdrUiState {
    fn default() -> Self {
        Self {
            palette: SdrPalette::SdrPlusPlus,
            avg_window: SdrAvgWindow::W16,
            peak_decay: true,
            show_wifi_bands: true,
            show_ble_markers: true,
            show_peak_hold: true,
            min_db: -94.0,
            max_db: -56.0,
            auto_range_init: false,
            wf_texture: None,
            wf_tex_seq: 0,
            wf_tex_palette: SdrPalette::SdrPlusPlus,
            wf_tex_min_db: -94.0,
            wf_tex_max_db: -56.0,
            wf_tex_bins: SDR_DEFAULT_BINS,
            last_seq_smoothed: 0,
            disp_avg: vec![-92.0; SDR_DEFAULT_BINS],
            disp_peak: vec![-92.0; SDR_DEFAULT_BINS],
            disp_initialized: false,
        }
    }
}

fn describe_freq(freq_mhz: f32) -> String {
    let mut tags = Vec::new();
    if (freq_mhz - 2402.0).abs() <= 0.75 {
        tags.push("BLE Adv Ch 37");
    } else if (freq_mhz - 2426.0).abs() <= 0.75 {
        tags.push("BLE Adv Ch 38");
    } else if (freq_mhz - 2480.0).abs() <= 0.75 {
        tags.push("BLE Adv Ch 39");
    }
    if (2402.0..=2422.0).contains(&freq_mhz) {
        tags.push("Wi-Fi Ch 1");
    }
    if (2427.0..=2447.0).contains(&freq_mhz) {
        tags.push("Wi-Fi Ch 6");
    }
    if (2452.0..=2472.0).contains(&freq_mhz) {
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
    let num_bins = sdr.bins.len().max(2);
    if sdr_ui.disp_avg.len() != num_bins {
        sdr_ui.disp_avg = vec![-92.0; num_bins];
        sdr_ui.disp_peak = vec![-92.0; num_bins];
        sdr_ui.disp_initialized = false;
    }

    // 1. Top Control & Telemetry Strip
    let ctl_resp = egui::Frame::NONE
        .fill(Color32::from_rgb(14, 20, 32))
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 52, 74)))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("📡 2.4 GHz HARDWARE SDR2")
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
                        "Peak: {:.2} MHz ({:.1} dBm)",
                        sdr.peak_freq_f32, sdr.peak_dbm_f32
                    ))
                    .monospace()
                    .color(Color32::from_rgb(251, 191, 36)),
                );
                ui.separator();
                ui.label(
                    RichText::new(format!("Floor: {:.1} dBm", sdr.floor_dbm_f32))
                        .monospace()
                        .color(Color32::from_rgb(148, 163, 184)),
                );
                ui.separator();

                ui.label(RichText::new("Gain:").small().weak());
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
                    sdr_ui.disp_peak = sdr_ui.disp_avg.clone();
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
                for pal in SdrPalette::ALL {
                    if ui
                        .selectable_label(sdr_ui.palette == pal, pal.label())
                        .clicked()
                    {
                        sdr_ui.palette = pal;
                    }
                }
                ui.separator();
                ui.label(RichText::new("Span:").small().weak());
                for (lbl, sk, st) in [
                    ("Full 80M", 2_402_000u32, 500u32),
                    ("Ch 1 (20M)", 2_402_000, 125),
                    ("Ch 6 (20M)", 2_427_000, 125),
                    ("Ch 11 (20M)", 2_452_000, 125),
                    ("BLE 38 (5M)", 2_423_500, 32),
                ] {
                    let active = sdr.start_khz == sk && sdr.step_khz == st;
                    if ui.selectable_label(active, lbl).clicked() {
                        send_cmd(UiCommand::SdrTune {
                            start_khz: sk,
                            step_khz: st,
                        });
                    }
                }
                ui.separator();
                ui.label(RichText::new("RBW:").small().weak());
                for (m, lbl) in [(0u8, "Narrow"), (1, "Med"), (2, "Wide")] {
                    if ui.selectable_label(sdr.rbw_mode == m, lbl).clicked() {
                        send_cmd(UiCommand::SdrSetRbw(m));
                    }
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Avg:").small().weak());
                for win in SdrAvgWindow::ALL {
                    if ui
                        .selectable_label(sdr_ui.avg_window == win, win.label())
                        .clicked()
                    {
                        sdr_ui.avg_window = win;
                    }
                }
                ui.separator();
                ui.label(RichText::new("Range:").small().weak());
                ui.add(
                    egui::Slider::new(&mut sdr_ui.min_db, -100.0..=-65.0)
                        .fixed_decimals(0)
                        .prefix("Min ")
                        .suffix(" dB"),
                );
                if sdr_ui.max_db < sdr_ui.min_db + 12.0 {
                    sdr_ui.max_db = (sdr_ui.min_db + 12.0).min(-35.0);
                }
                ui.add(
                    egui::Slider::new(&mut sdr_ui.max_db, -80.0..=-35.0)
                        .fixed_decimals(0)
                        .prefix("Max ")
                        .suffix(" dB"),
                );
                if sdr_ui.min_db > sdr_ui.max_db - 12.0 {
                    sdr_ui.min_db = (sdr_ui.max_db - 12.0).max(-100.0);
                }
                if ui.small_button("Auto").clicked() {
                    sdr_ui.min_db = (sdr.floor_dbm_f32 - 2.0).floor().clamp(-100.0, -72.0);
                    sdr_ui.max_db = (sdr.floor_dbm_f32 + 34.0)
                        .ceil()
                        .clamp(sdr_ui.min_db + 24.0, -35.0);
                }
                ui.separator();
                ui.checkbox(&mut sdr_ui.show_peak_hold, "Peak");
                if sdr_ui.show_peak_hold {
                    ui.checkbox(&mut sdr_ui.peak_decay, "Decay");
                }
                ui.checkbox(&mut sdr_ui.show_wifi_bands, "Wi-Fi");
                ui.checkbox(&mut sdr_ui.show_ble_markers, "BLE");
            });
        });
    regions.register("sdr_controls", ctl_resp.response.rect);
    regions.sdr_start_mhz = sdr.start_khz as f32 / 1000.0;
    regions.sdr_span_mhz = sdr.span_mhz();

    // Auto-range once after initial 4 sweeps settle.
    if !sdr_ui.auto_range_init && sdr.waterfall.len() >= 4 {
        sdr_ui.auto_range_init = true;
        sdr_ui.min_db = (sdr.floor_dbm_f32 - 2.0).floor().clamp(-100.0, -72.0);
        sdr_ui.max_db = (sdr.floor_dbm_f32 + 34.0)
            .ceil()
            .clamp(sdr_ui.min_db + 24.0, -35.0);
    }

    // Recompute true linear-power (RMS) bucket average + peak-hold envelope.
    let win_sweeps = sdr_ui.avg_window.sweeps();
    if !sdr.waterfall.is_empty() {
        for i in 0..num_bins {
            sdr_ui.disp_avg[i] = rms_power_dbm(&sdr.waterfall, i, win_sweeps);
        }
        if !sdr_ui.disp_initialized {
            sdr_ui.disp_peak = sdr_ui.disp_avg.clone();
            sdr_ui.disp_initialized = true;
        }
    }
    if sdr.seq > 0 && sdr.seq != sdr_ui.last_seq_smoothed && !sdr.paused {
        let decay_step = if sdr_ui.peak_decay {
            (1.4 / sdr.fps.max(4.0)).clamp(0.05, 0.45)
        } else {
            0.0
        };
        for i in 0..num_bins {
            let v = sdr.bins[i].max(sdr_ui.disp_avg[i]);
            if v >= sdr_ui.disp_peak[i] {
                sdr_ui.disp_peak[i] = v;
            } else if decay_step > 0.0 {
                sdr_ui.disp_peak[i] = (sdr_ui.disp_peak[i] - decay_step).max(sdr_ui.disp_avg[i]);
            }
        }
        sdr_ui.last_seq_smoothed = sdr.seq;
    }

    let start_mhz = sdr.start_khz as f32 / 1000.0;
    let span_mhz = ((num_bins - 1) as f32 * sdr.step_khz as f32) / 1000.0;
    let end_mhz = start_mhz + span_mhz;

    let ch1_dbm = band_rms_dbm_mhz(&sdr_ui.disp_avg, sdr.start_khz, sdr.step_khz, 2402.0, 2422.0);
    let ch6_dbm = band_rms_dbm_mhz(&sdr_ui.disp_avg, sdr.start_khz, sdr.step_khz, 2427.0, 2447.0);
    let ch11_dbm = band_rms_dbm_mhz(&sdr_ui.disp_avg, sdr.start_khz, sdr.step_khz, 2452.0, 2472.0);

    ui.add_space(6.0);

    let avail = ui.available_size();
    let spec_h = (avail.y * 0.46).max(170.0);
    let wf_h = (avail.y - spec_h - 12.0).max(160.0);
    let pad_left = 48.0;
    let pad_right = 34.0;

    // -----------------------------------------------------------------------
    // 2. Live SDR++ Spectrum Analyzer
    // -----------------------------------------------------------------------
    let (spec_rect, spec_resp) =
        ui.allocate_exact_size(Vec2::new(avail.x, spec_h), Sense::hover());
    let painter = ui.painter_at(spec_rect);
    painter.rect_filled(spec_rect, CornerRadius::same(8), Color32::from_rgb(4, 7, 18));
    painter.rect_stroke(
        spec_rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, Color32::from_rgb(30, 44, 68)),
        egui::StrokeKind::Inside,
    );

    let plot = Rect::from_min_max(
        Pos2::new(spec_rect.min.x + pad_left, spec_rect.min.y + 18.0),
        Pos2::new(spec_rect.max.x - pad_right, spec_rect.max.y - 24.0),
    );
    regions.register("spectrum", spec_rect);
    regions.sdr_spec_plot = Some(plot);

    let db_span = (sdr_ui.max_db - sdr_ui.min_db).max(8.0);
    let freq_to_x = |f_mhz: f32| -> f32 {
        let t = (f_mhz - start_mhz) / span_mhz.max(0.001);
        plot.min.x + t.clamp(0.0, 1.0) * plot.width()
    };
    let bin_to_x = |i: usize| -> f32 {
        plot.min.x + (i as f32 / (num_bins - 1) as f32) * plot.width()
    };
    let dbm_to_y = |dbm: f32| -> f32 {
        let t = ((dbm - sdr_ui.min_db) / db_span).clamp(0.0, 1.0);
        plot.max.y - t * plot.height()
    };

    // Wi-Fi Ch 1/6/11 band shading when visible in span
    if sdr_ui.show_wifi_bands {
        for (ch, center, band_dbm, col) in [
            ("Ch 1", 2412.0f32, ch1_dbm, Color32::from_rgba_unmultiplied(56, 189, 248, 18)),
            ("Ch 6", 2437.0f32, ch6_dbm, Color32::from_rgba_unmultiplied(74, 222, 128, 18)),
            ("Ch 11", 2462.0f32, ch11_dbm, Color32::from_rgba_unmultiplied(251, 191, 36, 18)),
        ] {
            let x0 = freq_to_x((center - 10.0).max(start_mhz));
            let x1 = freq_to_x((center + 10.0).min(end_mhz));
            if x1 > x0 + 6.0 && (center + 10.0) >= start_mhz && (center - 10.0) <= end_mhz {
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(x0, plot.min.y), Pos2::new(x1, plot.max.y)),
                    0.0,
                    col,
                );
                if center >= start_mhz && center <= end_mhz {
                    let cx = freq_to_x(center);
                    painter.text(
                        Pos2::new(cx, plot.min.y - 3.0),
                        Align2::CENTER_BOTTOM,
                        format!("{ch} ({band_dbm:.0} dBm)"),
                        FontId::monospace(10.0),
                        Color32::from_rgb(186, 200, 218),
                    );
                }
            }
        }
    }

    if sdr_ui.show_ble_markers {
        for (lbl, freq) in [("BLE37", 2402.0f32), ("BLE38", 2426.0f32), ("BLE39", 2480.0f32)] {
            if freq >= start_mhz && freq <= end_mhz {
                let x = freq_to_x(freq);
                painter.line_segment(
                    [Pos2::new(x, plot.min.y), Pos2::new(x, plot.max.y)],
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(192, 132, 252, 95)),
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
    }

    // Dynamic dB graticule
    let db_step = if db_span <= 25.0 { 5 } else { 10 };
    let first_db = ((sdr_ui.min_db / db_step as f32).ceil() as i32) * db_step;
    let mut d = first_db;
    while (d as f32) <= sdr_ui.max_db {
        let y = dbm_to_y(d as f32);
        painter.line_segment(
            [Pos2::new(plot.min.x, y), Pos2::new(plot.max.x, y)],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(56, 78, 118, 95)),
        );
        painter.text(
            Pos2::new(plot.min.x - 6.0, y),
            Align2::RIGHT_CENTER,
            format!("{d}"),
            FontId::monospace(10.0),
            Color32::from_rgb(120, 138, 162),
        );
        d += db_step;
    }

    // Light 3-tap visual smoothing
    let mut avg_smooth = vec![0.0_f32; num_bins];
    let mut peak_smooth = vec![0.0_f32; num_bins];
    for i in 0..num_bins {
        let prev = i.saturating_sub(1);
        let next = (i + 1).min(num_bins - 1);
        if sdr_ui.avg_window == SdrAvgWindow::Raw {
            avg_smooth[i] = sdr.bins[i];
        } else {
            avg_smooth[i] =
                0.2 * sdr_ui.disp_avg[prev] + 0.6 * sdr_ui.disp_avg[i] + 0.2 * sdr_ui.disp_avg[next];
        }
        peak_smooth[i] =
            0.15 * sdr_ui.disp_peak[prev] + 0.70 * sdr_ui.disp_peak[i] + 0.15 * sdr_ui.disp_peak[next];
    }

    let mut avg_pts = Vec::with_capacity(num_bins);
    let mut peak_pts = Vec::with_capacity(num_bins);
    for i in 0..num_bins {
        let x = bin_to_x(i);
        avg_pts.push(Pos2::new(x, dbm_to_y(avg_smooth[i])));
        peak_pts.push(Pos2::new(x, dbm_to_y(peak_smooth[i])));
    }

    // Layer 1: Peak ribbon
    if sdr_ui.show_peak_hold && avg_pts.len() >= 2 {
        let ribbon_col = Color32::from_rgba_unmultiplied(250, 204, 21, 22);
        for i in 0..(num_bins - 1) {
            let quad = vec![avg_pts[i], avg_pts[i + 1], peak_pts[i + 1], peak_pts[i]];
            painter.add(egui::Shape::convex_polygon(quad, ribbon_col, Stroke::NONE));
        }
    }

    // Layer 2: Palette-colored SDR++ area fill under FFT trace
    if avg_pts.len() >= 2 {
        for i in 0..(num_bins - 1) {
            let mid_dbm = (avg_smooth[i] + avg_smooth[i + 1]) * 0.5;
            let c = sdr_ui.palette.color32(mid_dbm, sdr_ui.min_db, sdr_ui.max_db);
            let fill = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 120);
            let quad = vec![
                avg_pts[i],
                avg_pts[i + 1],
                Pos2::new(avg_pts[i + 1].x, plot.max.y),
                Pos2::new(avg_pts[i].x, plot.max.y),
            ];
            painter.add(egui::Shape::convex_polygon(quad, fill, Stroke::NONE));
        }
    }

    // Layer 3: Live burst impulses
    for i in 0..num_bins {
        let live_v = sdr.bins[i];
        if live_v > avg_smooth[i] + 3.5 {
            let x = avg_pts[i].x;
            let y_live = dbm_to_y(live_v);
            let c = sdr_ui.palette.color32(live_v, sdr_ui.min_db, sdr_ui.max_db);
            painter.line_segment(
                [Pos2::new(x, avg_pts[i].y), Pos2::new(x, y_live)],
                Stroke::new(1.6_f32, Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 165)),
            );
        }
    }

    // Layer 4: Peak hold + double-pass glowing SDR++ cyan FFT trace
    if sdr_ui.show_peak_hold && peak_pts.len() >= 2 {
        painter.add(egui::Shape::line(
            peak_pts,
            Stroke::new(1.3_f32, Color32::from_rgba_unmultiplied(253, 224, 71, 215)),
        ));
    }
    if avg_pts.len() >= 2 {
        painter.add(egui::Shape::line(
            avg_pts.clone(),
            Stroke::new(4.2_f32, Color32::from_rgba_unmultiplied(0, 210, 255, 65)),
        ));
        painter.add(egui::Shape::line(
            avg_pts,
            Stroke::new(1.7_f32, Color32::from_rgb(125, 211, 252)),
        ));
    }

    // Right-side SDR++ vertical colorbar legend
    let cb_x = plot.max.x + 8.0;
    let cb_w = 12.0;
    let steps = 48;
    let sh = plot.height() / steps as f32;
    for s in 0..steps {
        let t = 1.0 - (s as f32 + 0.5) / steps as f32;
        let [r, g, b] = sdr_ui.palette.color_rgb_norm(t);
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(cb_x, plot.min.y + s as f32 * sh), Vec2::new(cb_w, sh + 0.6)),
            0.0,
            Color32::from_rgb(r, g, b),
        );
    }
    painter.rect_stroke(
        Rect::from_min_size(Pos2::new(cb_x, plot.min.y), Vec2::new(cb_w, plot.height())),
        0.0,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(148, 163, 184, 90)),
        egui::StrokeKind::Inside,
    );

    // Dynamic frequency axis ticks
    let f_step = if span_mhz > 50.0 {
        10.0
    } else if span_mhz > 18.0 {
        5.0
    } else if span_mhz > 7.0 {
        2.0
    } else {
        1.0
    };
    let mut f = (start_mhz / f_step).ceil() * f_step;
    while f <= end_mhz + 0.001 {
        let x = freq_to_x(f);
        painter.line_segment(
            [Pos2::new(x, plot.max.y), Pos2::new(x, plot.max.y + 4.0)],
            Stroke::new(1.0_f32, Color32::from_rgb(100, 116, 139)),
        );
        painter.text(
            Pos2::new(x, plot.max.y + 6.0),
            Align2::CENTER_TOP,
            if span_mhz <= 10.0 {
                format!("{f:.1}")
            } else {
                format!("{:.0}", f)
            },
            FontId::monospace(10.0),
            Color32::from_rgb(148, 163, 184),
        );
        f += f_step;
    }

    let mut hover_bin: Option<usize> = None;
    if let Some(pos) = spec_resp.hover_pos() {
        if plot.contains(pos) {
            let frac = ((pos.x - plot.min.x) / plot.width()).clamp(0.0, 1.0);
            hover_bin = Some(((frac * (num_bins - 1) as f32).round() as usize).min(num_bins - 1));
        }
    }

    ui.add_space(6.0);

    // -----------------------------------------------------------------------
    // 3. Real-Time GPU-Interpolated SDR++ Waterfall
    // -----------------------------------------------------------------------
    let (wf_rect, wf_resp) =
        ui.allocate_exact_size(Vec2::new(avail.x, wf_h), Sense::hover());
    let wf_painter = ui.painter_at(wf_rect);
    wf_painter.rect_filled(wf_rect, CornerRadius::same(8), Color32::from_rgb(4, 7, 18));
    wf_painter.rect_stroke(
        wf_rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, Color32::from_rgb(30, 44, 68)),
        egui::StrokeKind::Inside,
    );

    let wf_plot = Rect::from_min_max(
        Pos2::new(wf_rect.min.x + pad_left, wf_rect.min.y + 8.0),
        Pos2::new(wf_rect.max.x - pad_right, wf_rect.max.y - 20.0),
    );
    regions.register("waterfall", wf_rect);
    regions.sdr_wf_plot = Some(wf_plot);

    if let Some(pos) = wf_resp.hover_pos() {
        if wf_plot.contains(pos) {
            let frac = ((pos.x - wf_plot.min.x) / wf_plot.width()).clamp(0.0, 1.0);
            hover_bin = Some(((frac * (num_bins - 1) as f32).round() as usize).min(num_bins - 1));
        }
    }

    let range_changed = (sdr_ui.wf_tex_min_db - sdr_ui.min_db).abs() > 0.05
        || (sdr_ui.wf_tex_max_db - sdr_ui.max_db).abs() > 0.05;
    if sdr_ui.wf_texture.is_none()
        || sdr_ui.wf_tex_seq != sdr.wf_seq
        || sdr_ui.wf_tex_palette != sdr_ui.palette
        || sdr_ui.wf_tex_bins != num_bins
        || range_changed
    {
        let mut rgba = vec![0u8; num_bins * MAX_SDR_WF_ROWS * 4];
        for row_idx in 0..MAX_SDR_WF_ROWS {
            let row = sdr.waterfall.get(row_idx);
            for x in 0..num_bins {
                let dbm = row.and_then(|r| r.get(x).copied()).unwrap_or(-100.0);
                let [r, g, b] = sdr_ui.palette.color_rgb(dbm, sdr_ui.min_db, sdr_ui.max_db);
                let o = (row_idx * num_bins + x) * 4;
                rgba[o] = r;
                rgba[o + 1] = g;
                rgba[o + 2] = b;
                rgba[o + 3] = 255;
            }
        }
        let img = ColorImage::from_rgba_unmultiplied([num_bins, MAX_SDR_WF_ROWS], &rgba);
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
        sdr_ui.wf_tex_min_db = sdr_ui.min_db;
        sdr_ui.wf_tex_max_db = sdr_ui.max_db;
        sdr_ui.wf_tex_bins = num_bins;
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
            "2.4 GHz Hardware Spectrogram ({:.2}–{:.2} MHz • {} kHz/bin • {} bins • frame #{})",
            start_mhz, end_mhz, sdr.step_khz, num_bins, sdr.seq
        ),
        FontId::monospace(10.0),
        Color32::from_rgb(148, 163, 184),
    );

    // Synced hover crosshair across spectrum + waterfall
    if let Some(bin) = hover_bin {
        let freq_mhz = (sdr.start_khz as f32 + bin as f32 * sdr.step_khz as f32) / 1000.0;
        let x = bin_to_x(bin);
        let cross_stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 165));
        painter.line_segment([Pos2::new(x, plot.min.y), Pos2::new(x, plot.max.y)], cross_stroke);
        wf_painter.line_segment(
            [Pos2::new(x, wf_plot.min.y), Pos2::new(x, wf_plot.max.y)],
            cross_stroke,
        );

        let tip = format!(
            "{:.2} MHz  |  Live: {:.1}  Avg: {:.1}  Peak: {:.1} dBm  |  {}",
            freq_mhz,
            sdr.bins[bin],
            sdr_ui.disp_avg[bin],
            sdr_ui.disp_peak[bin],
            describe_freq(freq_mhz)
        );
        let tip_font = FontId::monospace(10.5);
        let galley = painter.layout_no_wrap(tip.clone(), tip_font.clone(), Color32::from_rgb(226, 232, 240));
        let tip_w = (galley.size().x + 18.0).min(plot.width() - 12.0);
        let tip_x = x.clamp(plot.min.x + tip_w * 0.5 + 4.0, plot.max.x - tip_w * 0.5 - 4.0);
        let tip_rect = Rect::from_center_size(Pos2::new(tip_x, plot.min.y + 24.0), Vec2::new(tip_w, 22.0));
        painter.rect_filled(tip_rect, CornerRadius::same(5), Color32::from_rgba_unmultiplied(4, 7, 18, 235));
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
