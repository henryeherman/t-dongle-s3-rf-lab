//! High-resolution 2.4 GHz Hardware RF Spectrum Analyzer & SDR++-Style Workspace.

use std::collections::VecDeque;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};

use crate::tutor_overlay::UiRegions;
use crate::worker::UiCommand;

pub const SDR_DEFAULT_BINS: usize = 160;
pub const MAX_SDR_WF_ROWS: usize = 220;

const MIN_BAND_KHZ: u32 = 2_400_000;
const MAX_BAND_KHZ: u32 = 2_485_000;
/// Discrete hardware step sizes (kHz/bin) for 160-bin spans: 80M, 40M, 20M, 10M, 5M, 2.5M.
pub const STEP_LADDER_KHZ: [u32; 6] = [500, 250, 125, 64, 32, 16];

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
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

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "sdrpp" | "sdr++" | "classic" => Some(Self::SdrPlusPlus),
            "inferno" => Some(Self::Inferno),
            "turbo" => Some(Self::Turbo),
            "plasma" => Some(Self::Plasma),
            "viridis" => Some(Self::Viridis),
            _ => None,
        }
    }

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
}

fn lerp_stops(stops: &[(f32, [f32; 3])], t: f32) -> [u8; 3] {
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let f = ((t - t0) / (t1 - t0).max(1e-6)).clamp(0.0, 1.0);
            return [
                (c0[0] + (c1[0] - c0[0]) * f).round() as u8,
                (c0[1] + (c1[1] - c0[1]) * f).round() as u8,
                (c0[2] + (c1[2] - c0[2]) * f).round() as u8,
            ];
        }
    }
    let last = stops[stops.len() - 1].1;
    [last[0] as u8, last[1] as u8, last[2] as u8]
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SdrAvgWindow {
    W1,
    W6,
    #[default]
    W16,
    W40,
    W90,
}

impl SdrAvgWindow {
    pub const ALL: [SdrAvgWindow; 5] = [
        SdrAvgWindow::W1,
        SdrAvgWindow::W6,
        SdrAvgWindow::W16,
        SdrAvgWindow::W40,
        SdrAvgWindow::W90,
    ];

    pub fn sweeps(self) -> usize {
        match self {
            SdrAvgWindow::W1 => 1,
            SdrAvgWindow::W6 => 6,
            SdrAvgWindow::W16 => 16,
            SdrAvgWindow::W40 => 40,
            SdrAvgWindow::W90 => 90,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SdrAvgWindow::W1 => "Raw",
            SdrAvgWindow::W6 => "6",
            SdrAvgWindow::W16 => "16",
            SdrAvgWindow::W40 => "40",
            SdrAvgWindow::W90 => "90",
        }
    }
}

#[derive(Clone, Debug)]
pub struct SdrBookmark {
    pub name: String,
    pub start_khz: u32,
    pub step_khz: u32,
    pub rbw: Option<u8>,
    pub builtin: bool,
}

/// UI-level SDR++ commands issued via `--ctl` socket and drained on the egui thread.
#[derive(Clone, Debug)]
pub enum SdrUiAction {
    SetPalette(SdrPalette),
    SetRange { min_db: f32, max_db: f32 },
    AutoRange,
    CaptureBaseline,
    SetBaselineEnabled(bool),
    ClearBaseline,
    SetMarkers { m1: Option<f32>, m2: Option<f32> },
}

fn default_bookmarks() -> Vec<SdrBookmark> {
    vec![
        SdrBookmark { name: "Full 2.4 GHz (80M)".into(), start_khz: 2_402_000, step_khz: 500, rbw: Some(0), builtin: true },
        SdrBookmark { name: "Wi-Fi Ch 1 (2412M)".into(), start_khz: 2_402_000, step_khz: 125, rbw: Some(0), builtin: true },
        SdrBookmark { name: "Wi-Fi Ch 6 (2437M)".into(), start_khz: 2_427_000, step_khz: 125, rbw: Some(0), builtin: true },
        SdrBookmark { name: "Wi-Fi Ch 11 (2462M)".into(), start_khz: 2_452_000, step_khz: 125, rbw: Some(0), builtin: true },
        SdrBookmark { name: "BLE Adv 37 (2402M)".into(), start_khz: 2_400_000, step_khz: 32, rbw: Some(0), builtin: true },
        SdrBookmark { name: "BLE Adv 38 (2426M)".into(), start_khz: 2_423_500, step_khz: 32, rbw: Some(0), builtin: true },
        SdrBookmark { name: "BLE Adv 39 (2480M)".into(), start_khz: 2_477_500, step_khz: 32, rbw: Some(0), builtin: true },
        SdrBookmark { name: "Zigbee Ch 15 (2425M)".into(), start_khz: 2_422_500, step_khz: 32, rbw: Some(0), builtin: true },
    ]
}

fn clamp_start_khz(start_khz: i64, step_khz: u32, num_bins: usize) -> u32 {
    let span_khz = (num_bins.saturating_sub(1) as u32) * step_khz;
    let max_start = MAX_BAND_KHZ.saturating_sub(span_khz).max(MIN_BAND_KHZ) as i64;
    start_khz.clamp(MIN_BAND_KHZ as i64, max_start) as u32
}

/// True linear-power (RMS) average over a window of recent waterfall sweeps for bin `i`.
fn rms_dbm_over_sweeps(wf: &VecDeque<Vec<f32>>, bin: usize, max_sweeps: usize) -> f32 {
    let n = wf.len().min(max_sweeps.max(1));
    if n == 0 {
        return -92.0;
    }
    let mut sum_mw = 0.0_f64;
    for row in wf.iter().take(n) {
        let v = row.get(bin).copied().unwrap_or(-92.0) as f64;
        sum_mw += 10.0_f64.powf(v / 10.0);
    }
    (10.0 * (sum_mw / n as f64).max(1e-12).log10()).clamp(-100.0, -20.0) as f32
}

/// True linear-power (RMS) average across a frequency range `[lo_mhz, hi_mhz]`.
fn rms_band_dbm_range(bins: &[f32], start_khz: u32, step_khz: u32, lo_mhz: f32, hi_mhz: f32) -> f32 {
    let mut sum_mw = 0.0_f64;
    let mut n = 0usize;
    for (i, &v) in bins.iter().enumerate() {
        let f_mhz = (start_khz as f32 + i as f32 * step_khz as f32) / 1000.0;
        if f_mhz >= lo_mhz && f_mhz <= hi_mhz {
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
    pub show_all_wifi_ch: bool,
    pub show_ble_markers: bool,
    pub show_zigbee_bands: bool,
    pub show_peak_hold: bool,
    pub min_db: f32,
    pub max_db: f32,
    pub auto_range_init: bool,
    pub spec_split_ratio: f32,

    // VFO + interactive markers
    pub vfo_khz: u32,
    pub click_mode_markers: bool,
    pub marker1_mhz: Option<f32>,
    pub marker2_mhz: Option<f32>,
    pub next_marker_is_m2: bool,

    // Hardware spur baseline calibration ("Zero Floor")
    pub baseline_enabled: bool,
    pub baseline_offsets: Vec<f32>,
    pub baseline_start_khz: u32,
    pub baseline_step_khz: u32,
    pub baseline_rev: u64,

    // Frequency Manager bookmarks
    pub bookmarks: Vec<SdrBookmark>,
    pub new_bookmark_name: String,
    pub export_notice: Option<String>,
    pub last_tune_sent: Option<Instant>,

    // GPU waterfall texture cache
    pub wf_texture: Option<TextureHandle>,
    pub wf_tex_seq: u64,
    pub wf_tex_palette: SdrPalette,
    pub wf_tex_min_db: f32,
    pub wf_tex_max_db: f32,
    pub wf_tex_bins: usize,
    pub wf_tex_baseline_key: (bool, u64),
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
            show_all_wifi_ch: true,
            show_ble_markers: true,
            show_zigbee_bands: false,
            show_peak_hold: true,
            min_db: -94.0,
            max_db: -56.0,
            auto_range_init: false,
            spec_split_ratio: 0.48,
            vfo_khz: 2_437_000,
            click_mode_markers: false,
            marker1_mhz: None,
            marker2_mhz: None,
            next_marker_is_m2: false,
            baseline_enabled: false,
            baseline_offsets: Vec::new(),
            baseline_start_khz: 0,
            baseline_step_khz: 0,
            baseline_rev: 0,
            bookmarks: default_bookmarks(),
            new_bookmark_name: String::new(),
            export_notice: None,
            last_tune_sent: None,
            wf_texture: None,
            wf_tex_seq: 0,
            wf_tex_palette: SdrPalette::SdrPlusPlus,
            wf_tex_min_db: -94.0,
            wf_tex_max_db: -56.0,
            wf_tex_bins: SDR_DEFAULT_BINS,
            wf_tex_baseline_key: (false, 0),
            last_seq_smoothed: 0,
            disp_avg: vec![-92.0; SDR_DEFAULT_BINS],
            disp_peak: vec![-92.0; SDR_DEFAULT_BINS],
            disp_initialized: false,
        }
    }
}

impl SdrUiState {
    pub fn baseline_matches(&self, sdr: &SdrState) -> bool {
        !self.baseline_offsets.is_empty()
            && self.baseline_offsets.len() == sdr.bins.len()
            && self.baseline_start_khz == sdr.start_khz
            && self.baseline_step_khz == sdr.step_khz
    }

    pub fn spur_offset(&self, sdr: &SdrState, bin: usize) -> f32 {
        if self.baseline_enabled && self.baseline_matches(sdr) {
            self.baseline_offsets.get(bin).copied().unwrap_or(0.0)
        } else {
            0.0
        }
    }

    pub fn capture_baseline(&mut self, sdr: &SdrState) {
        let src = if self.disp_avg.len() == sdr.bins.len() {
            &self.disp_avg
        } else {
            &sdr.bins
        };
        if src.is_empty() {
            return;
        }
        let mut sorted = src.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        // Anchor to 30th percentile floor so subtracting spurs leaves noise floor intact.
        let floor = sorted[sorted.len() * 3 / 10];
        self.baseline_offsets = src.iter().map(|&v| (v - floor).max(0.0)).collect();
        self.baseline_start_khz = sdr.start_khz;
        self.baseline_step_khz = sdr.step_khz;
        self.baseline_enabled = true;
        self.baseline_rev = self.baseline_rev.wrapping_add(1);
    }

    pub fn clear_baseline(&mut self) {
        self.baseline_offsets.clear();
        self.baseline_enabled = false;
        self.baseline_rev = self.baseline_rev.wrapping_add(1);
    }

    pub fn place_marker(&mut self, freq_mhz: f32) {
        if !self.next_marker_is_m2 || self.marker1_mhz.is_none() {
            self.marker1_mhz = Some(freq_mhz);
            self.next_marker_is_m2 = true;
        } else {
            self.marker2_mhz = Some(freq_mhz);
            self.next_marker_is_m2 = false;
        }
    }

    pub fn freq_to_bin(sdr: &SdrState, freq_mhz: f32) -> Option<usize> {
        let n = sdr.bins.len();
        if n < 2 || sdr.step_khz == 0 {
            return None;
        }
        let f_khz = freq_mhz * 1000.0;
        let idx = ((f_khz - sdr.start_khz as f32) / sdr.step_khz as f32).round() as isize;
        if idx >= 0 && (idx as usize) < n {
            Some(idx as usize)
        } else {
            None
        }
    }

    pub fn export_csv(&mut self, sdr: &SdrState) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = format!("tdongle_sdr_{ts}.csv");
        let mut out = String::from("freq_mhz,live_dbm,avg_dbm,peak_dbm,spur_offset_db\n");
        for i in 0..sdr.bins.len() {
            let f_mhz = (sdr.start_khz as f32 + i as f32 * sdr.step_khz as f32) / 1000.0;
            let off = self.spur_offset(sdr, i);
            let live = (sdr.bins[i] - off).max(-100.0);
            let avg = (self.disp_avg.get(i).copied().unwrap_or(live) - off).max(-100.0);
            let peak = (self.disp_peak.get(i).copied().unwrap_or(live) - off).max(-100.0);
            out.push_str(&format!("{f_mhz:.3},{live:.2},{avg:.2},{peak:.2},{off:.2}\n"));
        }
        match std::fs::write(&path, out) {
            Ok(_) => self.export_notice = Some(format!("Saved {path}")),
            Err(e) => self.export_notice = Some(format!("CSV save failed: {e}")),
        }
    }
}

pub fn apply_sdr_ui_action(sdr_ui: &mut SdrUiState, sdr: &SdrState, action: SdrUiAction) {
    match action {
        SdrUiAction::SetPalette(p) => sdr_ui.palette = p,
        SdrUiAction::SetRange { min_db, max_db } => {
            sdr_ui.min_db = min_db.clamp(-100.0, -65.0);
            sdr_ui.max_db = max_db.clamp(sdr_ui.min_db + 12.0, -35.0);
            sdr_ui.auto_range_init = true;
        }
        SdrUiAction::AutoRange => {
            sdr_ui.min_db = (sdr.floor_dbm_f32 - 2.0).floor().clamp(-100.0, -72.0);
            sdr_ui.max_db = (sdr.floor_dbm_f32 + 34.0)
                .ceil()
                .clamp(sdr_ui.min_db + 24.0, -35.0);
            sdr_ui.auto_range_init = true;
        }
        SdrUiAction::CaptureBaseline => sdr_ui.capture_baseline(sdr),
        SdrUiAction::SetBaselineEnabled(en) => {
            sdr_ui.baseline_enabled = en && sdr_ui.baseline_matches(sdr);
            sdr_ui.baseline_rev = sdr_ui.baseline_rev.wrapping_add(1);
        }
        SdrUiAction::ClearBaseline => sdr_ui.clear_baseline(),
        SdrUiAction::SetMarkers { m1, m2 } => {
            sdr_ui.marker1_mhz = m1;
            sdr_ui.marker2_mhz = m2;
            sdr_ui.next_marker_is_m2 = m1.is_some() && m2.is_none();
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
    if (2402.0..=2482.0).contains(&freq_mhz) {
        let ch = (((freq_mhz - 2412.0) / 5.0).round() as i32 + 1).clamp(1, 13);
        let center = 2412.0 + (ch - 1) as f32 * 5.0;
        if (freq_mhz - center).abs() <= 2.5 {
            tags.push(match ch {
                1 => "Wi-Fi Ch 1",
                2 => "Wi-Fi Ch 2",
                3 => "Wi-Fi Ch 3",
                4 => "Wi-Fi Ch 4",
                5 => "Wi-Fi Ch 5",
                6 => "Wi-Fi Ch 6",
                7 => "Wi-Fi Ch 7",
                8 => "Wi-Fi Ch 8",
                9 => "Wi-Fi Ch 9",
                10 => "Wi-Fi Ch 10",
                11 => "Wi-Fi Ch 11",
                12 => "Wi-Fi Ch 12",
                _ => "Wi-Fi Ch 13",
            });
        }
    }
    if tags.is_empty() {
        "2.4 GHz ISM".to_string()
    } else {
        tags.join(" • ")
    }
}

/// SDR++-style collapsible left sidebar modules (shown in place of RF Lab panels in SDR Mode).
pub fn draw_sdr_sidebar(
    ui: &mut egui::Ui,
    sdr: &SdrState,
    sdr_ui: &mut SdrUiState,
    send_cmd: &impl Fn(UiCommand),
) {
    // 1. Source & Hardware
    egui::CollapsingHeader::new(
        RichText::new("📡 Source & Hardware")
            .strong()
            .color(Color32::from_rgb(56, 189, 248)),
    )
    .default_open(true)
    .show(ui, |ui| {
        ui.horizontal(|ui| {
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
            if sdr.peak_dbm_f32 >= -40.0 {
                ui.label(
                    RichText::new("CLIP!")
                        .monospace()
                        .strong()
                        .color(Color32::from_rgb(248, 113, 113)),
                );
            }
        });
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("RBW LPF:").small().weak());
            for (m, lbl) in [(0u8, "Narrow ~3M"), (1u8, "Med ~6M"), (2u8, "Wide 20M")] {
                if ui.selectable_label(sdr.rbw_mode == m, lbl).clicked() {
                    send_cmd(UiCommand::SdrSetRbw(m));
                }
            }
        });
        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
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
        });
    });

    ui.add_space(4.0);

    // 2. Display & Waterfall
    egui::CollapsingHeader::new(
        RichText::new("🎨 Display & Waterfall")
            .strong()
            .color(Color32::from_rgb(192, 132, 252)),
    )
    .default_open(true)
    .show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for pal in SdrPalette::ALL {
                ui.selectable_value(&mut sdr_ui.palette, pal, pal.label());
            }
        });
        ui.add_space(3.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Min dB").small().weak());
            let r = ui.add(
                egui::Slider::new(&mut sdr_ui.min_db, -100.0..=-65.0)
                    .fixed_decimals(0)
                    .suffix(" dBm"),
            );
            if r.changed() && sdr_ui.max_db < sdr_ui.min_db + 12.0 {
                sdr_ui.max_db = (sdr_ui.min_db + 12.0).min(-35.0);
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Max dB").small().weak());
            let r = ui.add(
                egui::Slider::new(&mut sdr_ui.max_db, -80.0..=-35.0)
                    .fixed_decimals(0)
                    .suffix(" dBm"),
            );
            if r.changed() && sdr_ui.min_db > sdr_ui.max_db - 12.0 {
                sdr_ui.min_db = (sdr_ui.max_db - 12.0).max(-100.0);
            }
        });
        ui.horizontal(|ui| {
            if ui.small_button("Auto Range").clicked() {
                apply_sdr_ui_action(sdr_ui, sdr, SdrUiAction::AutoRange);
            }
            ui.label(RichText::new("Split").small().weak());
            ui.add(
                egui::Slider::new(&mut sdr_ui.spec_split_ratio, 0.28..=0.72)
                    .show_value(false),
            );
        });
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Avg:").small().weak());
            for w in SdrAvgWindow::ALL {
                ui.selectable_value(&mut sdr_ui.avg_window, w, w.label());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut sdr_ui.show_peak_hold, "Peak");
            if sdr_ui.show_peak_hold {
                ui.checkbox(&mut sdr_ui.peak_decay, "Decay");
            }
            ui.checkbox(&mut sdr_ui.show_wifi_bands, "Wi-Fi");
            ui.checkbox(&mut sdr_ui.show_all_wifi_ch, "Ch 1-11");
            ui.checkbox(&mut sdr_ui.show_ble_markers, "BLE");
            ui.checkbox(&mut sdr_ui.show_zigbee_bands, "Zigbee");
        });
    });

    ui.add_space(4.0);

    // 3. Spur Baseline Calibration ("Zero Floor")
    egui::CollapsingHeader::new(
        RichText::new("🧹 Spur Baseline (Zero Floor)")
            .strong()
            .color(Color32::from_rgb(74, 222, 128)),
    )
    .default_open(true)
    .show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Capture Baseline")
                .on_hover_text(
                    "Snapshots current quiet-room spurs (e.g. 2448 MHz USB harmonic) and subtracts excess above floor",
                )
                .clicked()
            {
                sdr_ui.capture_baseline(sdr);
            }
            let has_match = sdr_ui.baseline_matches(sdr);
            ui.add_enabled_ui(has_match, |ui| {
                if ui.checkbox(&mut sdr_ui.baseline_enabled, "Subtract Spurs").changed() {
                    sdr_ui.baseline_rev = sdr_ui.baseline_rev.wrapping_add(1);
                }
            });
            if !sdr_ui.baseline_offsets.is_empty() && ui.small_button("Clear").clicked() {
                sdr_ui.clear_baseline();
            }
        });
        let note = if sdr_ui.baseline_enabled && sdr_ui.baseline_matches(sdr) {
            let max_spur = sdr_ui
                .baseline_offsets
                .iter()
                .copied()
                .fold(0.0_f32, f32::max);
            format!("Active (max spur -{max_spur:.1} dB neutralized)")
        } else if !sdr_ui.baseline_offsets.is_empty() && !sdr_ui.baseline_matches(sdr) {
            "Span changed — recapture baseline for this span".to_string()
        } else {
            "Not calibrated (click in quiet spectrum)".to_string()
        };
        ui.label(RichText::new(note).small().weak());
    });

    ui.add_space(4.0);

    // 4. Delta Markers (M1 / M2)
    egui::CollapsingHeader::new(
        RichText::new("📏 Delta Markers (M1 / M2)")
            .strong()
            .color(Color32::from_rgb(251, 191, 36)),
    )
    .default_open(true)
    .show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Left-Click:").small().weak());
            ui.selectable_value(&mut sdr_ui.click_mode_markers, false, "Tune VFO");
            ui.selectable_value(&mut sdr_ui.click_mode_markers, true, "Drop M1/M2");
        });
        ui.label(
            RichText::new("Tip: Right-click or Shift+Click always drops M1/M2; scroll zooms; drag pans.")
                .small()
                .weak(),
        );
        let fmt_m = |m: Option<f32>| -> (String, Option<f32>) {
            match m {
                Some(f) => {
                    let db = SdrUiState::freq_to_bin(sdr, f).map(|b| {
                        (sdr_ui.disp_avg.get(b).copied().unwrap_or(sdr.bins[b])
                            - sdr_ui.spur_offset(sdr, b))
                        .max(-100.0)
                    });
                    let txt = match db {
                        Some(v) => format!("{f:.2} MHz ({v:.1} dBm)"),
                        None => format!("{f:.2} MHz (off-span)"),
                    };
                    (txt, db)
                }
                None => ("--".to_string(), None),
            }
        };
        let (m1_txt, m1_db) = fmt_m(sdr_ui.marker1_mhz);
        let (m2_txt, m2_db) = fmt_m(sdr_ui.marker2_mhz);
        ui.label(
            RichText::new(format!("M1: {m1_txt}"))
                .monospace()
                .small()
                .color(Color32::from_rgb(251, 191, 36)),
        );
        ui.label(
            RichText::new(format!("M2: {m2_txt}"))
                .monospace()
                .small()
                .color(Color32::from_rgb(244, 114, 182)),
        );
        if let (Some(f1), Some(f2)) = (sdr_ui.marker1_mhz, sdr_ui.marker2_mhz) {
            let df = (f2 - f1).abs();
            let ddb = match (m1_db, m2_db) {
                (Some(a), Some(b)) => format!("{:+.1} dB", b - a),
                _ => "--".to_string(),
            };
            let lo = f1.min(f2);
            let hi = f1.max(f2);
            let corr_avg: Vec<f32> = (0..sdr.bins.len())
                .map(|i| {
                    (sdr_ui.disp_avg.get(i).copied().unwrap_or(sdr.bins[i])
                        - sdr_ui.spur_offset(sdr, i))
                    .max(-100.0)
                })
                .collect();
            let band_pwr = rms_band_dbm_range(&corr_avg, sdr.start_khz, sdr.step_khz, lo, hi);
            ui.label(
                RichText::new(format!("Δf: {df:.2} MHz | ΔdB: {ddb} | Band: {band_pwr:.1} dBm"))
                    .monospace()
                    .small()
                    .color(Color32::from_rgb(56, 189, 248)),
            );
        }
        if (sdr_ui.marker1_mhz.is_some() || sdr_ui.marker2_mhz.is_some())
            && ui.small_button("Clear Markers").clicked()
        {
            sdr_ui.marker1_mhz = None;
            sdr_ui.marker2_mhz = None;
            sdr_ui.next_marker_is_m2 = false;
        }
    });

    ui.add_space(4.0);

    // 5. Frequency Manager (Bookmarks)
    egui::CollapsingHeader::new(
        RichText::new("🔖 Frequency Manager")
            .strong()
            .color(Color32::from_rgb(56, 189, 248)),
    )
    .default_open(false)
    .show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut sdr_ui.new_bookmark_name)
                    .hint_text("Bookmark name...")
                    .desired_width(185.0),
            );
            if ui.small_button("+ Save").clicked() {
                let name = if sdr_ui.new_bookmark_name.trim().is_empty() {
                    format!("{:.2} MHz", sdr_ui.vfo_khz as f32 / 1000.0)
                } else {
                    sdr_ui.new_bookmark_name.trim().to_string()
                };
                sdr_ui.bookmarks.push(SdrBookmark {
                    name,
                    start_khz: sdr.start_khz,
                    step_khz: sdr.step_khz,
                    rbw: Some(sdr.rbw_mode),
                    builtin: false,
                });
                sdr_ui.new_bookmark_name.clear();
            }
        });
        ui.add_space(4.0);
        let mut remove_idx: Option<usize> = None;
        let mut tune_req: Option<(u32, u32, Option<u8>)> = None;
        for (idx, bm) in sdr_ui.bookmarks.iter().enumerate() {
            ui.horizontal(|ui| {
                let active = sdr.start_khz == bm.start_khz && sdr.step_khz == bm.step_khz;
                if ui.selectable_label(active, &bm.name).clicked() {
                    tune_req = Some((bm.start_khz, bm.step_khz, bm.rbw));
                }
                if !bm.builtin {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").clicked() {
                            remove_idx = Some(idx);
                        }
                    });
                }
            });
        }
        if let Some(i) = remove_idx {
            sdr_ui.bookmarks.remove(i);
        }
        if let Some((sk, st, rbw)) = tune_req {
            sdr_ui.vfo_khz = sk + ((sdr.bins.len().saturating_sub(1) as u32) * st) / 2;
            send_cmd(UiCommand::SdrTune { start_khz: sk, step_khz: st });
            if let Some(r) = rbw {
                send_cmd(UiCommand::SdrSetRbw(r));
            }
        }
    });

    ui.add_space(4.0);

    // 6. Export & Mode Switch
    egui::CollapsingHeader::new(
        RichText::new("💾 Export & Mode Switch")
            .strong()
            .color(Color32::from_rgb(251, 191, 36)),
    )
    .default_open(true)
    .show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.button("📄 Export Spectrum CSV").clicked() {
                sdr_ui.export_csv(sdr);
            }
        });
        if let Some(ref note) = sdr_ui.export_notice {
            ui.label(RichText::new(note).small().color(Color32::from_rgb(74, 222, 128)));
        }
        ui.add_space(6.0);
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

    let start_mhz = sdr.start_khz as f32 / 1000.0;
    let span_mhz = sdr.span_mhz();
    let end_mhz = start_mhz + span_mhz;

    // Keep VFO inside active span when span jumps via preset/bookmark.
    let vfo_mhz_cur = sdr_ui.vfo_khz as f32 / 1000.0;
    if vfo_mhz_cur < start_mhz || vfo_mhz_cur > end_mhz {
        sdr_ui.vfo_khz = sdr.start_khz + ((num_bins as u32 - 1) * sdr.step_khz) / 2;
    }

    // 1. Compact SDR++ Top VFO & Span Ribbon
    let ctl_resp = egui::Frame::NONE
        .fill(Color32::from_rgb(10, 15, 26))
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 52, 74)))
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                // Iconic SDR++ big VFO frequency digit readout
                ui.label(
                    RichText::new(format!("{:.3} MHz", sdr_ui.vfo_khz as f32 / 1000.0))
                        .monospace()
                        .strong()
                        .size(18.0)
                        .color(Color32::from_rgb(56, 189, 248)),
                );
                ui.separator();

                ui.label(RichText::new("Span:").small().weak());
                for (step, lbl) in [
                    (500u32, "80M"),
                    (250u32, "40M"),
                    (125u32, "20M"),
                    (64u32, "10M"),
                    (32u32, "5M"),
                    (16u32, "2.5M"),
                ] {
                    let active = sdr.step_khz == step;
                    if ui.selectable_label(active, lbl).clicked() {
                        let new_span = (num_bins as u32 - 1) * step;
                        let sk = if step >= 500 {
                            2_402_000
                        } else {
                            clamp_start_khz(
                                sdr_ui.vfo_khz as i64 - (new_span as i64 / 2),
                                step,
                                num_bins,
                            )
                        };
                        send_cmd(UiCommand::SdrTune { start_khz: sk, step_khz: step });
                    }
                }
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
                        "Peak {:.2}M ({:.1} dBm)",
                        sdr.peak_freq_f32, sdr.peak_dbm_f32
                    ))
                    .monospace()
                    .small()
                    .color(Color32::from_rgb(251, 191, 36)),
                );
                ui.separator();
                ui.label(
                    RichText::new(format!("Floor {:.1} dBm", sdr.floor_dbm_f32))
                        .monospace()
                        .small()
                        .color(Color32::from_rgb(148, 163, 184)),
                );
                if sdr_ui.baseline_enabled && sdr_ui.baseline_matches(sdr) {
                    ui.separator();
                    ui.label(
                        RichText::new("SPUR-ZERO")
                            .monospace()
                            .small()
                            .strong()
                            .color(Color32::from_rgb(74, 222, 128)),
                    );
                }
            });
        });
    regions.register("sdr_controls", ctl_resp.response.rect);
    regions.sdr_start_mhz = start_mhz;
    regions.sdr_span_mhz = span_mhz;

    // Auto-range once after initial 4 sweeps settle.
    if !sdr_ui.auto_range_init && sdr.waterfall.len() >= 4 {
        apply_sdr_ui_action(sdr_ui, sdr, SdrUiAction::AutoRange);
    }

    // Recompute true linear-power (RMS) bucket average + peak-hold envelope (raw, pre-baseline).
    let win_sweeps = sdr_ui.avg_window.sweeps();
    if !sdr.waterfall.is_empty() {
        let mut target_avg = vec![-92.0_f32; num_bins];
        for (i, slot) in target_avg.iter_mut().enumerate() {
            *slot = rms_dbm_over_sweeps(&sdr.waterfall, i, win_sweeps);
        }
        if !sdr_ui.disp_initialized {
            sdr_ui.disp_avg = target_avg;
            sdr_ui.disp_peak = sdr_ui.disp_avg.clone();
            sdr_ui.disp_initialized = true;
            sdr_ui.last_seq_smoothed = sdr.seq;
        } else if sdr.seq != sdr_ui.last_seq_smoothed && !sdr.paused {
            sdr_ui.last_seq_smoothed = sdr.seq;
            let decay = if sdr_ui.peak_decay {
                (1.4 / sdr.fps.max(4.0)).clamp(0.05, 0.45)
            } else {
                0.0
            };
            for i in 0..num_bins {
                sdr_ui.disp_avg[i] = target_avg[i];
                let v = sdr.bins[i].max(sdr_ui.disp_avg[i]);
                if v >= sdr_ui.disp_peak[i] {
                    sdr_ui.disp_peak[i] = v;
                } else {
                    sdr_ui.disp_peak[i] = (sdr_ui.disp_peak[i] - decay).max(sdr_ui.disp_avg[i]);
                }
            }
        }
    }

    // Apply non-destructive spur baseline subtraction for display & markers.
    let mut corr_live = vec![-100.0_f32; num_bins];
    let mut corr_avg = vec![-92.0_f32; num_bins];
    let mut corr_peak = vec![-92.0_f32; num_bins];
    for i in 0..num_bins {
        let off = sdr_ui.spur_offset(sdr, i);
        corr_live[i] = (sdr.bins[i] - off).max(-100.0);
        corr_avg[i] = (sdr_ui.disp_avg[i] - off).max(-100.0);
        corr_peak[i] = (sdr_ui.disp_peak[i] - off).max(-100.0);
    }

    ui.add_space(6.0);

    let avail = ui.available_size();
    let total_h = (avail.y - 12.0).max(340.0);
    let spec_h = (total_h * sdr_ui.spec_split_ratio).clamp(150.0, total_h - 150.0);
    let wf_h = (total_h - spec_h - 8.0).max(150.0);

    let pad_left = 48.0_f32;
    let pad_right = 40.0_f32;
    let pad_top = 24.0_f32;
    let pad_bottom = 26.0_f32;
    let db_min = sdr_ui.min_db;
    let db_max = sdr_ui.max_db.max(db_min + 8.0);

    // -----------------------------------------------------------------------
    // 2. Interactive SDR++ Spectrum Analyzer Plot
    // -----------------------------------------------------------------------
    let (spec_rect, spec_resp) =
        ui.allocate_exact_size(Vec2::new(avail.x, spec_h), Sense::click_and_drag());
    let painter = ui.painter_at(spec_rect);
    painter.rect_filled(spec_rect, CornerRadius::same(8), Color32::from_rgb(4, 7, 18));
    painter.rect_stroke(
        spec_rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, Color32::from_rgb(30, 44, 68)),
        egui::StrokeKind::Inside,
    );

    let plot = Rect::from_min_max(
        Pos2::new(spec_rect.min.x + pad_left, spec_rect.min.y + pad_top),
        Pos2::new(spec_rect.max.x - pad_right, spec_rect.max.y - pad_bottom),
    );
    let cb_rect = Rect::from_min_max(
        Pos2::new(plot.max.x + 10.0, plot.min.y),
        Pos2::new(plot.max.x + 24.0, plot.max.y),
    );
    regions.register("spectrum", spec_rect);
    regions.sdr_spec_plot = Some(plot);

    let freq_to_x = |f_mhz: f32| -> f32 {
        let t = (f_mhz - start_mhz) / span_mhz.max(0.001);
        plot.min.x + t * plot.width()
    };
    let bin_to_x = |bin: usize| -> f32 {
        plot.min.x + (bin as f32 / (num_bins - 1) as f32) * plot.width()
    };
    let db_to_y = |dbm: f32| -> f32 {
        let t = ((dbm - db_min) / (db_max - db_min)).clamp(0.0, 1.0);
        plot.max.y - t * plot.height()
    };

    // Wi-Fi Ch 1 / 6 / 11 band overlays
    if sdr_ui.show_wifi_bands {
        let bands = [
            ("Ch 1", 2412.0_f32, Color32::from_rgba_unmultiplied(56, 189, 248, 16)),
            ("Ch 6", 2437.0_f32, Color32::from_rgba_unmultiplied(74, 222, 128, 16)),
            ("Ch 11", 2462.0_f32, Color32::from_rgba_unmultiplied(250, 204, 21, 16)),
        ];
        for (lbl, center, fill) in bands {
            let x0 = freq_to_x((center - 10.0).max(start_mhz));
            let x1 = freq_to_x((center + 10.0).min(end_mhz));
            if x1 > x0 + 6.0 && (center + 10.0) >= start_mhz && (center - 10.0) <= end_mhz {
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(x0, plot.min.y), Pos2::new(x1, plot.max.y)),
                    CornerRadius::ZERO,
                    fill,
                );
                if center >= start_mhz && center <= end_mhz {
                    let avg_db =
                        rms_band_dbm_range(&corr_avg, sdr.start_khz, sdr.step_khz, center - 10.0, center + 10.0);
                    painter.text(
                        Pos2::new(freq_to_x(center), plot.min.y - 12.0),
                        Align2::CENTER_CENTER,
                        format!("{lbl} ({avg_db:.0} dBm)"),
                        FontId::monospace(10.0),
                        Color32::from_rgb(148, 163, 184),
                    );
                }
            }
        }
    }

    // All Wi-Fi Ch 1..13 center ticks + auto-highlight busiest 20 MHz channel (Ch 1..11)
    if sdr_ui.show_all_wifi_ch {
        let mut hottest: Option<(i32, f32)> = None;
        for ch in 1..=11 {
            let c = 2412.0 + (ch - 1) as f32 * 5.0;
            if c >= start_mhz && c <= end_mhz {
                let pwr = rms_band_dbm_range(&corr_avg, sdr.start_khz, sdr.step_khz, c - 10.0, c + 10.0);
                if hottest.map(|(_, hp)| pwr > hp).unwrap_or(true) {
                    hottest = Some((ch, pwr));
                }
            }
        }
        for ch in 1..=13 {
            let c = 2412.0 + (ch - 1) as f32 * 5.0;
            if c >= start_mhz && c <= end_mhz {
                let x = freq_to_x(c);
                let is_hot = hottest.map(|(hc, _)| hc == ch).unwrap_or(false);
                let tick_col = if is_hot {
                    Color32::from_rgba_unmultiplied(251, 146, 60, 220)
                } else if ch <= 11 {
                    Color32::from_rgba_unmultiplied(148, 163, 184, 130)
                } else {
                    Color32::from_rgba_unmultiplied(100, 116, 139, 90)
                };
                painter.line_segment(
                    [Pos2::new(x, plot.min.y), Pos2::new(x, plot.min.y + if is_hot { 20.0 } else { 9.0 })],
                    Stroke::new(if is_hot { 1.5_f32 } else { 1.0_f32 }, tick_col),
                );
                let lbl = if is_hot {
                    format!("C{ch}★")
                } else {
                    format!("C{ch}")
                };
                painter.text(
                    Pos2::new(x, plot.min.y + if is_hot { 26.0 } else { 15.0 }),
                    Align2::CENTER_CENTER,
                    lbl,
                    FontId::monospace(if is_hot { 9.5 } else { 8.5 }),
                    tick_col,
                );
            }
        }
    }

    // Zigbee 802.15.4 channels (11..26 at 2405 + 5*(ch-11) MHz)
    if sdr_ui.show_zigbee_bands {
        for ch in 11..=26 {
            let f = 2405.0 + (ch - 11) as f32 * 5.0;
            if f >= start_mhz && f <= end_mhz {
                let x = freq_to_x(f);
                painter.line_segment(
                    [Pos2::new(x, plot.max.y - 14.0), Pos2::new(x, plot.max.y)],
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(52, 211, 153, 140)),
                );
                painter.text(
                    Pos2::new(x, plot.max.y - 16.0),
                    Align2::CENTER_BOTTOM,
                    format!("Z{ch}"),
                    FontId::monospace(8.5),
                    Color32::from_rgb(52, 211, 153),
                );
            }
        }
    }

    // BLE Advertising channel markers (37 / 38 / 39)
    if sdr_ui.show_ble_markers {
        for (idx, &freq) in [2402.0_f32, 2426.0, 2480.0].iter().enumerate() {
            if freq >= start_mhz && freq <= end_mhz {
                let x = freq_to_x(freq);
                let mut y = plot.min.y;
                while y < plot.max.y {
                    let y2 = (y + 4.0).min(plot.max.y);
                    painter.line_segment(
                        [Pos2::new(x, y), Pos2::new(x, y2)],
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(192, 132, 252, 110)),
                    );
                    y += 8.0;
                }
                painter.text(
                    Pos2::new(x, plot.min.y + 8.0),
                    Align2::CENTER_CENTER,
                    format!("BLE{}", 37 + idx),
                    FontId::monospace(9.5),
                    Color32::from_rgb(216, 180, 254),
                );
            }
        }
    }

    // Horizontal dB graticule
    let db_span = db_max - db_min;
    let db_step = if db_span <= 25.0 { 5.0 } else { 10.0 };
    let mut db = (db_min / db_step).ceil() * db_step;
    while db <= db_max + 0.01 {
        let y = db_to_y(db);
        painter.line_segment(
            [Pos2::new(plot.min.x, y), Pos2::new(plot.max.x, y)],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(56, 78, 118, 92)),
        );
        painter.text(
            Pos2::new(plot.min.x - 6.0, y),
            Align2::RIGHT_CENTER,
            format!("{db:.0}"),
            FontId::monospace(10.0),
            Color32::from_rgb(100, 116, 139),
        );
        db += db_step;
    }

    // Light vertical 3-point curve smoothing for crisp visual trace
    let mut avg_smooth = vec![-92.0_f32; num_bins];
    for i in 0..num_bins {
        if sdr_ui.avg_window == SdrAvgWindow::W1 {
            avg_smooth[i] = corr_live[i];
        } else {
            let l = corr_avg[i.saturating_sub(1)];
            let c = corr_avg[i];
            let r = corr_avg[(i + 1).min(num_bins - 1)];
            avg_smooth[i] = 0.2 * l + 0.6 * c + 0.2 * r;
        }
    }

    // SDR++ signature gradient fill under smoothed FFT curve
    for i in 0..num_bins - 1 {
        let x0 = bin_to_x(i);
        let x1 = bin_to_x(i + 1);
        let y0 = db_to_y(avg_smooth[i]);
        let y1 = db_to_y(avg_smooth[i + 1]);
        let ym = 0.5 * (y0 + y1);
        let [cr, cg, cb] = sdr_ui.palette.color_rgb(
            0.5 * (avg_smooth[i] + avg_smooth[i + 1]),
            db_min,
            db_max,
        );
        let fill_col = Color32::from_rgba_unmultiplied(cr, cg, cb, 84);
        painter.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(x0, plot.max.y),
                Pos2::new(x0, y0),
                Pos2::new(x1, y1),
                Pos2::new(x1, plot.max.y),
            ],
            fill_col,
            Stroke::NONE,
        ));
        if ym < plot.max.y - 2.0 {
            let lower = Color32::from_rgba_unmultiplied(0, 32, 110, 48);
            let y_mid = plot.max.y - (plot.max.y - ym) * 0.45;
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x0, y_mid), Pos2::new(x1, plot.max.y)),
                CornerRadius::ZERO,
                lower,
            );
        }
    }

    // Subtle peak-hold gold trace
    if sdr_ui.show_peak_hold {
        let peak_pts: Vec<Pos2> = (0..num_bins).map(|i| Pos2::new(bin_to_x(i), db_to_y(corr_peak[i]))).collect();
        painter.add(egui::Shape::line(
            peak_pts,
            Stroke::new(1.25_f32, Color32::from_rgba_unmultiplied(250, 204, 21, 205)),
        ));
    }

    // Instantaneous live burst ticks above RMS
    for i in 0..num_bins {
        let live_v = corr_live[i];
        let avg_v = avg_smooth[i];
        if live_v > avg_v + 3.5 {
            let x = bin_to_x(i);
            let [cr, cg, cb] = sdr_ui.palette.color_rgb(live_v, db_min, db_max);
            painter.line_segment(
                [Pos2::new(x, db_to_y(avg_v)), Pos2::new(x, db_to_y(live_v))],
                Stroke::new(1.4_f32, Color32::from_rgba_unmultiplied(cr, cg, cb, 175)),
            );
        }
    }

    // Double-pass glowing SDR++ cyan FFT trace
    let avg_pts: Vec<Pos2> = (0..num_bins).map(|i| Pos2::new(bin_to_x(i), db_to_y(avg_smooth[i]))).collect();
    painter.add(egui::Shape::line(
        avg_pts.clone(),
        Stroke::new(4.2_f32, Color32::from_rgba_unmultiplied(0, 210, 255, 78)),
    ));
    painter.add(egui::Shape::line(
        avg_pts,
        Stroke::new(1.7_f32, Color32::from_rgb(125, 211, 252)),
    ));

    // Right-hand SDR++ vertical palette colorbar legend (draggable to shift dB range!)
    let cb_steps = 64usize;
    for s in 0..cb_steps {
        let t0 = s as f32 / cb_steps as f32;
        let t1 = (s + 1) as f32 / cb_steps as f32;
        let [cr, cg, cb] = sdr_ui.palette.color_rgb_norm(1.0 - 0.5 * (t0 + t1));
        let y0 = cb_rect.min.y + t0 * cb_rect.height();
        let y1 = cb_rect.min.y + t1 * cb_rect.height() + 0.5;
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(cb_rect.min.x, y0), Pos2::new(cb_rect.max.x, y1)),
            CornerRadius::ZERO,
            Color32::from_rgb(cr, cg, cb),
        );
    }
    painter.rect_stroke(
        cb_rect,
        CornerRadius::same(2),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(148, 163, 184, 110)),
        egui::StrokeKind::Outside,
    );

    // Frequency ticks along bottom axis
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
            [Pos2::new(x, plot.min.y), Pos2::new(x, plot.max.y)],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(56, 78, 118, 52)),
        );
        let lbl = if span_mhz <= 10.0 {
            format!("{f:.1}")
        } else {
            format!("{f:.0}")
        };
        painter.text(
            Pos2::new(x, plot.max.y + 12.0),
            Align2::CENTER_CENTER,
            lbl,
            FontId::monospace(10.0),
            Color32::from_rgb(148, 163, 184),
        );
        f += f_step;
    }

    ui.add_space(6.0);

    // -----------------------------------------------------------------------
    // 3. Real-Time GPU-Interpolated SDR++ Waterfall
    // -----------------------------------------------------------------------
    let (wf_rect, wf_resp) =
        ui.allocate_exact_size(Vec2::new(avail.x, wf_h), Sense::click_and_drag());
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

    let baseline_key = (
        sdr_ui.baseline_enabled && sdr_ui.baseline_matches(sdr),
        sdr_ui.baseline_rev,
    );
    let range_changed = (sdr_ui.wf_tex_min_db - db_min).abs() > 0.05
        || (sdr_ui.wf_tex_max_db - db_max).abs() > 0.05;
    if sdr_ui.wf_texture.is_none()
        || sdr_ui.wf_tex_seq != sdr.wf_seq
        || sdr_ui.wf_tex_palette != sdr_ui.palette
        || sdr_ui.wf_tex_bins != num_bins
        || sdr_ui.wf_tex_baseline_key != baseline_key
        || range_changed
    {
        let mut rgba = vec![0u8; num_bins * MAX_SDR_WF_ROWS * 4];
        for row_idx in 0..MAX_SDR_WF_ROWS {
            let row = sdr.waterfall.get(row_idx);
            for x in 0..num_bins {
                let raw = row.and_then(|r| r.get(x).copied()).unwrap_or(-100.0);
                let dbm = (raw - sdr_ui.spur_offset(sdr, x)).max(-100.0);
                let [r, g, b] = sdr_ui.palette.color_rgb(dbm, db_min, db_max);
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
        sdr_ui.wf_tex_min_db = db_min;
        sdr_ui.wf_tex_max_db = db_max;
        sdr_ui.wf_tex_bins = num_bins;
        sdr_ui.wf_tex_baseline_key = baseline_key;
    }

    if let Some(ref tex) = sdr_ui.wf_texture {
        wf_painter.image(
            tex.id(),
            wf_plot,
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    // -----------------------------------------------------------------------
    // 4. Interactive Gestures: Click-to-Tune, Markers, Scroll-Zoom, Pan, Colorbar Drag
    // -----------------------------------------------------------------------
    let shift_held = ui.input(|i| i.modifiers.shift);
    let scroll_y = ui.input(|i| i.raw_scroll_delta.y);

    let mut hover_bin: Option<usize> = None;
    let mut hover_frac: Option<f32> = None;
    let mut over_colorbar = false;

    for (resp, area) in [(&spec_resp, plot), (&wf_resp, wf_plot)] {
        if let Some(pos) = resp.hover_pos() {
            if cb_rect.expand(4.0).contains(pos) {
                over_colorbar = true;
            } else if area.contains(pos) {
                let frac = ((pos.x - area.min.x) / area.width()).clamp(0.0, 1.0);
                hover_frac = Some(frac);
                hover_bin = Some(((frac * (num_bins - 1) as f32).round() as usize).min(num_bins - 1));
            }
        }

        // Colorbar vertical drag -> shift Min/Max dB offset
        if resp.dragged() {
            if let Some(orig) = resp.interact_pointer_pos() {
                if cb_rect.expand(8.0).contains(orig) {
                    let dy = resp.drag_delta().y;
                    if dy.abs() > 0.1 {
                        let ddb = (dy / cb_rect.height()) * (db_max - db_min);
                        let span = sdr_ui.max_db - sdr_ui.min_db;
                        sdr_ui.min_db = (sdr_ui.min_db + ddb).clamp(-100.0, -65.0);
                        sdr_ui.max_db = (sdr_ui.min_db + span).clamp(sdr_ui.min_db + 12.0, -35.0);
                        sdr_ui.auto_range_init = true;
                    }
                } else if area.contains(orig) && sdr.step_khz < 500 {
                    // Horizontal drag -> pan across 2400..2485 MHz
                    let dx = resp.drag_delta().x;
                    if dx.abs() > 2.0 {
                        let ok_rate = sdr_ui
                            .last_tune_sent
                            .map(|t| t.elapsed().as_millis() >= 120)
                            .unwrap_or(true);
                        if ok_rate {
                            let span_khz = (num_bins as f32 - 1.0) * sdr.step_khz as f32;
                            let delta_khz = -(dx / area.width()) * span_khz * 2.5;
                            let new_start = clamp_start_khz(
                                sdr.start_khz as i64 + delta_khz.round() as i64,
                                sdr.step_khz,
                                num_bins,
                            );
                            if new_start != sdr.start_khz {
                                sdr_ui.last_tune_sent = Some(Instant::now());
                                sdr_ui.vfo_khz = new_start + ((num_bins as u32 - 1) * sdr.step_khz) / 2;
                                send_cmd(UiCommand::SdrTune {
                                    start_khz: new_start,
                                    step_khz: sdr.step_khz,
                                });
                            }
                        }
                    }
                }
            }
        }

        // Right-click always places M1/M2
        if resp.secondary_clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if area.contains(pos) {
                    let frac = ((pos.x - area.min.x) / area.width()).clamp(0.0, 1.0);
                    let f_mhz = start_mhz + frac * span_mhz;
                    sdr_ui.place_marker(f_mhz);
                }
            }
        }

        // Left-click tunes VFO (or drops M1/M2 if Shift held or Marker Mode enabled)
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if area.contains(pos) {
                    let frac = ((pos.x - area.min.x) / area.width()).clamp(0.0, 1.0);
                    let f_khz = (sdr.start_khz as f32 + frac * (num_bins - 1) as f32 * sdr.step_khz as f32).round() as u32;
                    if shift_held || sdr_ui.click_mode_markers {
                        sdr_ui.place_marker(f_khz as f32 / 1000.0);
                    } else {
                        sdr_ui.vfo_khz = f_khz;
                        if sdr.step_khz < 500 {
                            let span_khz = (num_bins as u32 - 1) * sdr.step_khz;
                            let sk = clamp_start_khz(
                                f_khz as i64 - (span_khz as i64 / 2),
                                sdr.step_khz,
                                num_bins,
                            );
                            send_cmd(UiCommand::SdrTune {
                                start_khz: sk,
                                step_khz: sdr.step_khz,
                            });
                        }
                    }
                }
            }
        }
    }

    // Scroll wheel: zoom span anchored at cursor (or adjust contrast over colorbar)
    if scroll_y.abs() > 1.0 {
        if over_colorbar {
            let delta = if scroll_y > 0.0 { -3.0 } else { 3.0 };
            sdr_ui.max_db = (sdr_ui.max_db + delta).clamp(sdr_ui.min_db + 12.0, -35.0);
            sdr_ui.auto_range_init = true;
        } else if let Some(frac) = hover_frac {
            let ok_rate = sdr_ui
                .last_tune_sent
                .map(|t| t.elapsed().as_millis() >= 140)
                .unwrap_or(true);
            if ok_rate {
                let cur_idx = STEP_LADDER_KHZ
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, &s)| s.abs_diff(sdr.step_khz))
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                let next_idx = if scroll_y > 0.0 {
                    (cur_idx + 1).min(STEP_LADDER_KHZ.len() - 1)
                } else {
                    cur_idx.saturating_sub(1)
                };
                let new_step = STEP_LADDER_KHZ[next_idx];
                if new_step != sdr.step_khz {
                    let anchor_khz =
                        sdr.start_khz as f32 + frac * (num_bins - 1) as f32 * sdr.step_khz as f32;
                    let new_start = if new_step >= 500 {
                        2_402_000
                    } else {
                        clamp_start_khz(
                            (anchor_khz - frac * (num_bins - 1) as f32 * new_step as f32).round()
                                as i64,
                            new_step,
                            num_bins,
                        )
                    };
                    sdr_ui.vfo_khz = anchor_khz.round() as u32;
                    sdr_ui.last_tune_sent = Some(Instant::now());
                    send_cmd(UiCommand::SdrTune {
                        start_khz: new_start,
                        step_khz: new_step,
                    });
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // 5. Draw VFO Tuning Line + M1/M2 Delta Markers Across Both Plots
    // -----------------------------------------------------------------------
    let vfo_mhz = sdr_ui.vfo_khz as f32 / 1000.0;
    if vfo_mhz >= start_mhz && vfo_mhz <= end_mhz {
        let vx = freq_to_x(vfo_mhz);
        let vfo_col = Color32::from_rgba_unmultiplied(239, 68, 68, 210);
        painter.line_segment(
            [Pos2::new(vx, plot.min.y), Pos2::new(vx, plot.max.y)],
            Stroke::new(1.5_f32, vfo_col),
        );
        wf_painter.line_segment(
            [Pos2::new(vx, wf_plot.min.y), Pos2::new(vx, wf_plot.max.y)],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 120)),
        );
    }

    // Shaded delta band between M1 and M2
    if let (Some(f1), Some(f2)) = (sdr_ui.marker1_mhz, sdr_ui.marker2_mhz) {
        let lo = f1.min(f2).max(start_mhz);
        let hi = f1.max(f2).min(end_mhz);
        if hi > lo {
            let x0 = freq_to_x(lo);
            let x1 = freq_to_x(hi);
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x0, plot.min.y), Pos2::new(x1, plot.max.y)),
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(244, 114, 182, 22),
            );
        }
    }

    for (tag, mf, col) in [
        ("M1", sdr_ui.marker1_mhz, Color32::from_rgb(251, 191, 36)),
        ("M2", sdr_ui.marker2_mhz, Color32::from_rgb(244, 114, 182)),
    ] {
        if let Some(f_mhz) = mf {
            if f_mhz >= start_mhz && f_mhz <= end_mhz {
                let mx = freq_to_x(f_mhz);
                painter.line_segment(
                    [Pos2::new(mx, plot.min.y), Pos2::new(mx, plot.max.y)],
                    Stroke::new(1.4_f32, col),
                );
                wf_painter.line_segment(
                    [Pos2::new(mx, wf_plot.min.y), Pos2::new(mx, wf_plot.max.y)],
                    Stroke::new(1.1_f32, col),
                );
                let pill = Rect::from_center_size(Pos2::new(mx, plot.min.y + 10.0), Vec2::new(26.0, 15.0));
                painter.rect_filled(pill, CornerRadius::same(3), col);
                painter.text(
                    pill.center(),
                    Align2::CENTER_CENTER,
                    tag,
                    FontId::monospace(9.5),
                    Color32::from_rgb(10, 15, 26),
                );
            }
        }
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
            "2.4 GHz Hardware Spectrogram ({:.2}–{:.2} MHz • {} kHz/bin • {} bins • frame #{} • Click=VFO, Right/Shift=M1/M2, Scroll=Zoom)",
            start_mhz, end_mhz, sdr.step_khz, num_bins, sdr.seq
        ),
        FontId::monospace(9.5),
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
            corr_live[bin],
            corr_avg[bin],
            corr_peak[bin],
            describe_freq(freq_mhz)
        );
        let tip_font = FontId::monospace(10.5);
        let galley = painter.layout_no_wrap(tip.clone(), tip_font.clone(), Color32::from_rgb(226, 232, 240));
        let tip_w = (galley.size().x + 18.0).min(plot.width() - 12.0);
        let tip_x = x.clamp(plot.min.x + tip_w * 0.5 + 4.0, plot.max.x - tip_w * 0.5 - 4.0);
        let tip_rect = Rect::from_center_size(Pos2::new(tip_x, plot.min.y + 28.0), Vec2::new(tip_w, 22.0));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_sdr_state() -> SdrState {
        let mut s = SdrState::default();
        s.start_khz = 2_402_000;
        s.step_khz = 500;
        s.bins = vec![-88.0; 160];
        // Inject a 2448 MHz spur (bin 92) and a Ch 6 peak at 2437 MHz (bin 70)
        s.bins[70] = -60.0;
        s.bins[92] = -70.0;
        s.avg_bins = s.bins.clone();
        s.peak_bins = s.bins.clone();
        s.floor_dbm = -88;
        s.floor_dbm_f32 = -88.0;
        s.waterfall.push_front(s.bins.clone());
        s
    }

    #[test]
    fn palette_lookup_and_clamping() {
        assert_eq!(SdrPalette::from_name("sdr++"), Some(SdrPalette::SdrPlusPlus));
        assert_eq!(SdrPalette::from_name("INFERNO"), Some(SdrPalette::Inferno));
        assert_eq!(SdrPalette::from_name("unknown"), None);
        // Extremes clamp cleanly without panicking
        let lo = SdrPalette::SdrPlusPlus.color_rgb(-120.0, -96.0, -35.0);
        let hi = SdrPalette::SdrPlusPlus.color_rgb(-10.0, -96.0, -35.0);
        assert_eq!(lo, [0, 0, 28]);
        assert_eq!(hi, [255, 255, 255]);
    }

    #[test]
    fn clamp_start_khz_respects_2400_to_2485_band() {
        assert_eq!(clamp_start_khz(2_390_000, 500, 160), MIN_BAND_KHZ);
        // 160 bins * 500 kHz = 80,000 kHz span -> max start = 2,485,000 - 79,500 = 2,405,500
        assert_eq!(clamp_start_khz(2_460_000, 500, 160), 2_405_500);
        // Narrow 5 MHz span centered in-band stays untouched
        assert_eq!(clamp_start_khz(2_423_500, 32, 160), 2_423_500);
    }

    #[test]
    fn spur_baseline_cancels_fixed_spurs_non_destructively() {
        let sdr = sample_sdr_state();
        let mut ui = SdrUiState::default();
        ui.disp_avg = sdr.bins.clone();
        ui.capture_baseline(&sdr);
        assert!(ui.baseline_enabled);
        assert!(ui.baseline_matches(&sdr));
        // Spur at bin 92 (-70 dBm vs -88 dBm median floor) gets a +18 dB offset
        let off_spur = ui.spur_offset(&sdr, 92);
        assert!((off_spur - 18.0).abs() < 0.5, "got {off_spur}");
        assert!((sdr.bins[92] - off_spur - (-88.0)).abs() < 0.5);

        // Changing tuning invalidates baseline match automatically
        let mut zoomed = sdr.clone();
        zoomed.step_khz = 125;
        assert!(!ui.baseline_matches(&zoomed));
        assert_eq!(ui.spur_offset(&zoomed, 92), 0.0);
    }

    #[test]
    fn markers_freq_to_bin_and_rms_band_power() {
        let sdr = sample_sdr_state();
        assert_eq!(SdrUiState::freq_to_bin(&sdr, 2402.0), Some(0));
        assert_eq!(SdrUiState::freq_to_bin(&sdr, 2437.0), Some(70));
        assert_eq!(SdrUiState::freq_to_bin(&sdr, 2500.0), None);

        let mut ui = SdrUiState::default();
        ui.place_marker(2437.0);
        assert_eq!(ui.marker1_mhz, Some(2437.0));
        assert_eq!(ui.marker2_mhz, None);
        ui.place_marker(2448.0);
        assert_eq!(ui.marker2_mhz, Some(2448.0));

        // Linear-power RMS over Ch 6 (contains -60 dBm peak) > quiet Ch 1 (-88 dBm)
        let ch1 = rms_band_dbm_range(&sdr.bins, sdr.start_khz, sdr.step_khz, 2402.0, 2422.0);
        let ch6 = rms_band_dbm_range(&sdr.bins, sdr.start_khz, sdr.step_khz, 2427.0, 2447.0);
        assert!(ch6 > ch1 + 10.0, "ch6={ch6} ch1={ch1}");

        // apply_sdr_ui_action updates markers, range, and palette cleanly
        apply_sdr_ui_action(&mut ui, &sdr, SdrUiAction::SetPalette(SdrPalette::Turbo));
        assert_eq!(ui.palette, SdrPalette::Turbo);
        apply_sdr_ui_action(&mut ui, &sdr, SdrUiAction::SetRange { min_db: -95.0, max_db: -40.0 });
        assert_eq!(ui.min_db, -95.0);
        assert_eq!(ui.max_db, -40.0);
    }
}
