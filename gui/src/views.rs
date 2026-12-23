//! High-resolution native egui renderers for every T-Dongle S3 view.

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};

use crate::proto::*;
use crate::worker::{SharedState, UiCommand, WorkerHandle};

pub struct ViewUiState {
    pub ap_filter: String,
    pub group_by_radio: bool,
    pub connect_open: bool,
    pub connect_ssid: String,
    pub connect_password: String,
    pub connect_security_k: u8,
    pub connect_show_pass: bool,
    pub ble_filter: String,
    pub dist_kind: DistanceTargetKind,
    pub dist_env: DistanceEnv,
    pub dist_target: String,
    pub dist_tx_p1m: i32,
    pub selected_wifi_cells: std::collections::BTreeSet<String>,
    pub selected_ble_cells: std::collections::BTreeSet<String>,
    pub cell_env: DistanceEnv,
    pub cell_autostart: bool,
    pub wf_texture: Option<TextureHandle>,
    pub wf_last_len: usize,
    pub wf_last_top: [u32; 13],
}

impl Default for ViewUiState {
    fn default() -> Self {
        Self {
            ap_filter: String::new(),
            group_by_radio: true,
            connect_open: false,
            connect_ssid: String::new(),
            connect_password: String::new(),
            connect_security_k: 1,
            connect_show_pass: false,
            ble_filter: String::new(),
            dist_kind: DistanceTargetKind::Auto,
            dist_env: DistanceEnv::Indoor,
            dist_target: String::new(),
            dist_tx_p1m: 0,
            selected_wifi_cells: std::collections::BTreeSet::new(),
            selected_ble_cells: std::collections::BTreeSet::new(),
            cell_env: DistanceEnv::Open,
            cell_autostart: true,
            wf_texture: None,
            wf_last_len: 0,
            wf_last_top: [0; 13],
        }
    }
}

pub fn rssi_color(rssi: i32) -> Color32 {
    if rssi >= -60 {
        Color32::from_rgb(74, 222, 128)
    } else if rssi >= -75 {
        Color32::from_rgb(250, 204, 21)
    } else {
        Color32::from_rgb(248, 113, 113)
    }
}

pub fn waterfall_color(v: u8) -> Color32 {
    const STOPS: &[(u8, u8, u8, u8)] = &[
        (0, 6, 10, 34),
        (43, 0, 65, 215),
        (85, 0, 215, 225),
        (128, 30, 230, 70),
        (170, 255, 225, 10),
        (213, 255, 50, 10),
        (255, 255, 245, 230),
    ];
    for w in STOPS.windows(2) {
        let (p0, r0, g0, b0) = w[0];
        let (p1, r1, g1, b1) = w[1];
        if v <= p1 {
            let span = (p1 - p0) as i32;
            let t = (v - p0) as i32;
            let r = (r0 as i32 + ((r1 as i32 - r0 as i32) * t) / span) as u8;
            let g = (g0 as i32 + ((g1 as i32 - g0 as i32) * t) / span) as u8;
            let b = (b0 as i32 + ((b1 as i32 - b0 as i32) * t) / span) as u8;
            return Color32::from_rgb(r, g, b);
        }
    }
    Color32::WHITE
}

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgb(20, 26, 36))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 72)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(14))
}

fn draw_rssi_bar(ui: &mut egui::Ui, rssi: i32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 12.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 3.0, Color32::from_rgb(30, 38, 50));
    let frac = ((rssi + 95) as f32 / 60.0).clamp(0.04, 1.0);
    let fill = Rect::from_min_size(rect.min, Vec2::new(rect.width() * frac, rect.height()));
    p.rect_filled(fill, 3.0, rssi_color(rssi));
}

pub fn draw_hd_view(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    view: DisplayView,
    st: &SharedState,
    ui_state: &mut ViewUiState,
    worker: &WorkerHandle,
    time_s: f64,
) -> Option<DisplayView> {
    let mut jump_to = None;
    match view {
        DisplayView::Pet => draw_hd_pet(ui, st, worker, time_s),
        DisplayView::Overview => draw_hd_overview(ui, st),
        DisplayView::Channels => draw_hd_channels(ui, st, worker),
        DisplayView::Waterfall => draw_hd_waterfall(ui, ctx, st, ui_state, worker),
        DisplayView::Aps => jump_to = draw_hd_aps(ui, st, ui_state, worker),
        DisplayView::Link => draw_hd_link(ui, st, ui_state, worker),
        DisplayView::Distance | DisplayView::HuntWifi | DisplayView::HuntBle => {
            draw_hd_distance(ui, st, ui_state, worker, time_s)
        }
        DisplayView::Ble => jump_to = draw_hd_ble(ui, st, ui_state, worker),
    }
    jump_to
}

// ---------------------------------------------------------------------------
// 1. HD Pet Companion View (Mochi Kitten & Biscuit Puppy)
// ---------------------------------------------------------------------------

const KITTEN_SPRITE: [&str; 24] = [
    "........................",
    "....OO..........OO......",
    "...OFFO........OFFO.....",
    "...OFPO........OPFO.....",
    "...OFFPO..OO..OPFFO.....",
    "...OFFFPOOSOOOPFFFO.....",
    "....OFFFFFSFFFFFFO......",
    "...OFFFFFFSFFFFFFFO.....",
    "...OFFFFFFFFFFFFFFO.....",
    "..OOFFFFFFFFFFFFFFOO....",
    "...OFFFFFFFFFFFFFFO.....",
    "..OOFWFFFFPPFFFFWFOO....",
    "...OFPWWFFWWFFWWPFO.....",
    "....OFFFFFFFFFFFFO......",
    ".....OOFWWWWWWFOO.......",
    "....OFFWWWWWWWWFFO......",
    "....OFFWWWWWWWWFFO......",
    "....OSFWWWWWWWWFSO......",
    "....OFFWWWWWWWWFFO......",
    "....OFFFWWWWWWFFFO......",
    "....OOFWWOOOOOWFOO......",
    ".....OOWWO..OOWWO.......",
    "......OOO....OOO........",
    "........................",
];

const PUPPY_SPRITE: [&str; 24] = [
    "........................",
    "........................",
    "......OOOOOOOOOO........",
    "....OOFFFFFFFFFFOO......",
    "...OFFFFFFFFFFFFFFO.....",
    "..OOSSFFFFFFFFFFSSOO....",
    ".OSSSOFFFFFFFFFFOSSSO...",
    ".OSSSOFFFFFFFFFFOSSSO...",
    ".OSSSOFFFFFFFFFFOSSSO...",
    ".OSSSOFFFFFFFFFFOSSSO...",
    ".OSSSOFFFWWWWFFFOSSSO...",
    "..OSSOFFWWEEWWFFOSSO....",
    "..OSSOFFWWWWWWFFOSSO....",
    "...OO.OFPWWWWPFO.OO.....",
    "......OOFWWWWFOO........",
    ".....OFFWWWWWWFFO.......",
    ".....OFFWWWWWWFFO.......",
    ".....OFSWWWWWWFFO.......",
    ".....OFFWWWWWWFFO.......",
    ".....OFFFWWWWFFFO.......",
    ".....OOFWOOOOWFOO.......",
    "......OOWO..OWOO........",
    ".......OO....OO.........",
    "........................",
];

fn draw_hd_pet(ui: &mut egui::Ui, st: &SharedState, worker: &WorkerHandle, time_s: f64) {
    let species = st
        .status
        .as_ref()
        .map(|s| PetSpecies::from_i32(s.pet_species))
        .unwrap_or(PetSpecies::Kitten);
    let mood = st
        .status
        .as_ref()
        .map(|s| s.pet_mood.as_str())
        .filter(|m| !m.is_empty())
        .unwrap_or("curious");
    let pet_name = if species == PetSpecies::Kitten {
        "Mochi (Kitten)"
    } else {
        "Biscuit (Puppy)"
    };

    let (mood_accent, quote) = match mood {
        "booped" => (
            Color32::from_rgb(244, 114, 182),
            if species == PetSpecies::Kitten {
                "Purrrrr! <3"
            } else {
                "Woof! Good vibes! <3"
            },
        ),
        "happy" => (Color32::from_rgb(74, 222, 128), "Strong clean RF link!"),
        "excited" => (Color32::from_rgb(250, 204, 21), "New APs discovered!"),
        "sniffing" => (Color32::from_rgb(56, 189, 248), "Sniffing 2.4 GHz & BLE..."),
        "stressed" => (
            Color32::from_rgb(248, 113, 113),
            "Crowded channel — check Channels / Waterfall!",
        ),
        "weak" => (Color32::from_rgb(251, 146, 60), "Weak RSSI — move closer!"),
        "sleepy" => (Color32::from_rgb(167, 139, 250), "Quiet RF... zZz"),
        _ => (Color32::from_rgb(56, 189, 248), "Listening passively to the airwaves"),
    };

    ui.horizontal(|ui| {
        ui.heading(RichText::new(format!("RF Companion — {pet_name}")).size(22.0));
        ui.add_space(12.0);
        egui::Frame::new()
            .fill(mood_accent.linear_multiply(0.22))
            .stroke(Stroke::new(1.0_f32, mood_accent))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.label(RichText::new(mood.to_uppercase()).strong().color(mood_accent));
            });
    });
    ui.add_space(10.0);

    ui.columns(2, |cols| {
        // Left: Crisp HD 10x pixel-art pet canvas with bounce + eyes + particles.
        card_frame().show(&mut cols[0], |ui| {
            let canvas_size = Vec2::new(280.0, 260.0);
            let (rect, resp) = ui.allocate_exact_size(canvas_size, Sense::click());
            if resp.clicked() {
                worker.send(UiCommand::SetPet {
                    species,
                    boop: true,
                });
            }
            let p = ui.painter();
            p.rect_filled(rect, 8.0, Color32::from_rgb(10, 14, 22));
            // Subtle floor glow
            p.circle_filled(
                Pos2::new(rect.center().x, rect.bottom() - 26.0),
                75.0,
                mood_accent.linear_multiply(0.10),
            );

            let bob = ((time_s * 3.5).sin() * 4.0) as f32;
            let px = 9.0;
            let ox = rect.center().x - 12.0 * px;
            let oy = rect.center().y - 12.0 * px + bob;

            let sprite = if species == PetSpecies::Kitten {
                &KITTEN_SPRITE
            } else {
                &PUPPY_SPRITE
            };
            let (fur, stripe, cream, pink, outline) = if species == PetSpecies::Kitten {
                (
                    Color32::from_rgb(245, 165, 66),
                    Color32::from_rgb(185, 95, 28),
                    Color32::from_rgb(255, 240, 210),
                    Color32::from_rgb(245, 130, 165),
                    Color32::from_rgb(45, 28, 18),
                )
            } else {
                (
                    Color32::from_rgb(212, 162, 102),
                    Color32::from_rgb(122, 74, 38),
                    Color32::from_rgb(252, 238, 214),
                    Color32::from_rgb(240, 135, 160),
                    Color32::from_rgb(42, 26, 16),
                )
            };

            for (row, line) in sprite.iter().enumerate() {
                for (col, ch) in line.chars().enumerate() {
                    let c = match ch {
                        'O' => outline,
                        'F' => fur,
                        'S' => stripe,
                        'W' => cream,
                        'P' => pink,
                        'E' => Color32::from_rgb(25, 20, 20),
                        _ => continue,
                    };
                    let r = Rect::from_min_size(
                        Pos2::new(ox + col as f32 * px, oy + row as f32 * px),
                        Vec2::splat(px + 0.5),
                    );
                    p.rect_filled(r, 0.0, c);
                }
            }

            // Expressive eyes overlay
            let blink = ((time_s * 1.3) as i64) % 7 == 0 && (time_s.fract() < 0.14);
            let eye_y = oy + 8.5 * px;
            for eye_x in [ox + 8.5 * px, ox + 15.5 * px] {
                if mood == "sleepy" || blink {
                    p.line_segment(
                        [Pos2::new(eye_x - 6.0, eye_y), Pos2::new(eye_x + 6.0, eye_y)],
                        Stroke::new(3.0_f32, outline),
                    );
                } else if mood == "booped" || mood == "happy" {
                    p.line_segment(
                        [
                            Pos2::new(eye_x - 6.0, eye_y + 3.0),
                            Pos2::new(eye_x, eye_y - 4.0),
                        ],
                        Stroke::new(3.0_f32, outline),
                    );
                    p.line_segment(
                        [
                            Pos2::new(eye_x, eye_y - 4.0),
                            Pos2::new(eye_x + 6.0, eye_y + 3.0),
                        ],
                        Stroke::new(3.0_f32, outline),
                    );
                } else {
                    p.circle_filled(Pos2::new(eye_x, eye_y), 5.5, outline);
                    p.circle_filled(Pos2::new(eye_x - 1.8, eye_y - 1.8), 2.0, Color32::WHITE);
                }
            }

            // Floating mood particles
            let float_y = rect.top() + 26.0 + ((time_s * 3.0).sin() * 6.0) as f32;
            let particle = match mood {
                "booped" => "<3",
                "sleepy" => "zZz",
                "stressed" => "!",
                "excited" => "*",
                _ => "~",
            };
            p.text(
                Pos2::new(rect.right() - 36.0, float_y),
                egui::Align2::CENTER_CENTER,
                particle,
                FontId::proportional(20.0),
                mood_accent,
            );

            ui.add_space(6.0);
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Click pet to boop!").small().weak());
            });
        });

        // Right: Speech bubble + controls + live RF summary
        cols[1].vertical(|ui| {
            card_frame().show(ui, |ui| {
                ui.label(RichText::new("Speech").small().weak());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("\"{quote}\""))
                        .size(18.0)
                        .color(Color32::from_rgb(241, 245, 249)),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(species == PetSpecies::Kitten, "Mochi (Kitten)")
                        .clicked()
                    {
                        worker.send(UiCommand::SetPet {
                            species: PetSpecies::Kitten,
                            boop: true,
                        });
                    }
                    if ui
                        .selectable_label(species == PetSpecies::Puppy, "Biscuit (Puppy)")
                        .clicked()
                    {
                        worker.send(UiCommand::SetPet {
                            species: PetSpecies::Puppy,
                            boop: true,
                        });
                    }
                    if ui.button("Boop! <3").clicked() {
                        worker.send(UiCommand::SetPet {
                            species,
                            boop: true,
                        });
                    }
                });
            });

            ui.add_space(10.0);
            card_frame().show(ui, |ui| {
                ui.label(RichText::new("RF Environment").strong());
                ui.add_space(6.0);
                let ap_count = st
                    .channels
                    .as_ref()
                    .map(|c| c.total_aps)
                    .unwrap_or(st.aps.len() as u32);
                let best_ch = st.channels.as_ref().map(|c| c.best_channel).unwrap_or(0);
                let ble_count = st.ble_devices.len();
                egui::Grid::new("pet_rf_grid")
                    .num_columns(2)
                    .spacing([18.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Visible Wi-Fi APs:");
                        ui.strong(format!("{ap_count}"));
                        ui.end_row();
                        ui.label("Recommended 2.4G Ch:");
                        ui.strong(if best_ch > 0 {
                            format!("Channel {best_ch}")
                        } else {
                            "—".into()
                        });
                        ui.end_row();
                        ui.label("BLE 5 Devices Cached:");
                        ui.strong(format!("{ble_count}"));
                        ui.end_row();
                        if let Some(lq) = &st.link {
                            ui.label("Wi-Fi Link:");
                            if lq.connected {
                                ui.label(
                                    RichText::new(format!("{} ({} dBm)", lq.ssid, lq.rssi))
                                        .color(rssi_color(lq.rssi))
                                        .strong(),
                                );
                            } else {
                                ui.weak("Not associated (passive monitor)");
                            }
                            ui.end_row();
                        }
                    });
            });
        });
    });
}

// ---------------------------------------------------------------------------
// 2. HD Overview View
// ---------------------------------------------------------------------------

fn draw_hd_overview(ui: &mut egui::Ui, st: &SharedState) {
    let uptime_s = st
        .status
        .as_ref()
        .map(|s| s.uptime_ms / 1000)
        .unwrap_or(0);
    let clock = format!(
        "{:02}:{:02}:{:02}",
        uptime_s / 3600,
        (uptime_s / 60) % 60,
        uptime_s % 60
    );
    let ip = st
        .status
        .as_ref()
        .map(|s| s.ipv4.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Not connected");
    let boots = st.status.as_ref().map(|s| s.boot_presses).unwrap_or(0);
    let msg = st
        .status
        .as_ref()
        .map(|s| s.display_message.as_str())
        .unwrap_or("");

    ui.heading(RichText::new("Overview — T-Dongle S3 Status").size(22.0));
    ui.add_space(10.0);

    card_frame().show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(8.0);
            if !msg.is_empty() {
                ui.label(RichText::new("CUSTOM LCD BANNER").small().weak());
                ui.label(
                    RichText::new(msg)
                        .size(36.0)
                        .strong()
                        .color(Color32::from_rgb(250, 204, 21)),
                );
            } else {
                ui.label(RichText::new("DEVICE UPTIME").small().weak());
                ui.label(
                    RichText::new(clock)
                        .font(FontId::monospace(56.0))
                        .strong()
                        .color(Color32::from_rgb(250, 204, 21)),
                );
            }
            ui.add_space(8.0);
        });
    });

    ui.add_space(12.0);
    ui.columns(3, |cols| {
        card_frame().show(&mut cols[0], |ui| {
            ui.label(RichText::new("IPv4 Address").small().weak());
            ui.label(
                RichText::new(ip)
                    .size(20.0)
                    .strong()
                    .color(if ip.contains('.') {
                        Color32::from_rgb(74, 222, 128)
                    } else {
                        Color32::from_rgb(148, 163, 184)
                    }),
            );
        });
        card_frame().show(&mut cols[1], |ui| {
            ui.label(RichText::new("BOOT Button Presses").small().weak());
            ui.label(
                RichText::new(format!("{boots}"))
                    .size(20.0)
                    .strong()
                    .color(Color32::from_rgb(56, 189, 248)),
            );
        });
        card_frame().show(&mut cols[2], |ui| {
            ui.label(RichText::new("RF Badge").small().weak());
            if let Some(lq) = &st.link {
                if lq.connected {
                    ui.label(
                        RichText::new(format!("{} dBm (Ch {})", lq.rssi, lq.channel))
                            .size(20.0)
                            .strong()
                            .color(rssi_color(lq.rssi)),
                    );
                    return;
                }
            }
            let aps = st
                .channels
                .as_ref()
                .map(|c| c.total_aps)
                .unwrap_or(st.aps.len() as u32);
            ui.label(
                RichText::new(format!("{aps} APs visible"))
                    .size(20.0)
                    .strong()
                    .color(Color32::from_rgb(74, 222, 128)),
            );
        });
    });
}

// ---------------------------------------------------------------------------
// 3. HD 2.4 GHz Channels View
// ---------------------------------------------------------------------------

fn draw_hd_channels(ui: &mut egui::Ui, st: &SharedState, worker: &WorkerHandle) {
    ui.horizontal(|ui| {
        ui.heading(RichText::new("2.4 GHz Channel Congestion Analyzer").size(22.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Scan Wi-Fi Now").clicked() {
                worker.send(UiCommand::ScanWifi);
            }
        });
    });
    ui.add_space(8.0);

    let Some(rep) = &st.channels else {
        card_frame().show(ui, |ui| {
            ui.label("Waiting for channel report... click 'Scan Wi-Fi Now'.");
        });
        return;
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Best Channel: {}", rep.best_channel))
                .strong()
                .size(16.0)
                .color(Color32::from_rgb(74, 222, 128)),
        );
        ui.separator();
        ui.label(format!("Total APs: {}", rep.total_aps));
        if rep.non_standard_aps > 0 {
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "{} APs on overlapping non-1/6/11 channels",
                    rep.non_standard_aps
                ))
                .color(Color32::from_rgb(248, 113, 113)),
            );
        }
    });

    // Also surface any multi-SSID beacon overhead diagnostic detected from cached APs.
    if !st.aps.is_empty() {
        let high_overhead: Vec<_> = group_physical_radios(&st.aps)
            .into_iter()
            .filter(|g| g.aps.len() >= 4)
            .collect();
        if !high_overhead.is_empty() {
            ui.add_space(4.0);
            for g in &high_overhead {
                let airtime = (g.aps.len() as f32 * 2.7).round() as u32;
                let col = if g.aps.len() >= 6 {
                    Color32::from_rgb(248, 113, 113)
                } else {
                    Color32::from_rgb(250, 204, 21)
                };
                ui.label(
                    RichText::new(format!(
                        "⚠ High SSID beacon overhead: {} SSIDs on 1 physical radio (Ch {}, {} — ~{}% idle airtime)",
                        g.aps.len(),
                        g.channel,
                        g.radio_label,
                        airtime
                    ))
                    .small()
                    .strong()
                    .color(col),
                );
            }
        }
    }
    ui.add_space(8.0);

    card_frame().show(ui, |ui| {
        let desired = Vec2::new(ui.available_width().max(400.0), 270.0);
        let (rect, resp) = ui.allocate_exact_size(desired, Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 6.0, Color32::from_rgb(10, 14, 22));

        let max_score = rep
            .channels
            .iter()
            .map(|c| c.overlap_score)
            .max()
            .unwrap_or(120)
            .max(120) as f32;

        let chart_top = rect.top() + 24.0;
        let chart_bottom = rect.bottom() - 34.0;
        let chart_h = (chart_bottom - chart_top).max(40.0);
        let slot_w = (rect.width() - 24.0) / 13.0;

        // Horizontal grid lines
        for frac in [0.25f32, 0.5, 0.75, 1.0] {
            let y = chart_bottom - chart_h * frac;
            p.line_segment(
                [Pos2::new(rect.left() + 8.0, y), Pos2::new(rect.right() - 8.0, y)],
                Stroke::new(1.0_f32, Color32::from_rgb(26, 34, 48)),
            );
        }
        p.line_segment(
            [
                Pos2::new(rect.left() + 8.0, chart_bottom),
                Pos2::new(rect.right() - 8.0, chart_bottom),
            ],
            Stroke::new(1.5_f32, Color32::from_rgb(71, 85, 105)),
        );

        let hover_pos = resp.hover_pos();
        let mut hovered_ch: Option<&ChannelStats> = None;

        for (i, cs) in rep.channels.iter().enumerate() {
            let x0 = rect.left() + 12.0 + i as f32 * slot_w + slot_w * 0.14;
            let bw = (slot_w * 0.72).max(12.0);
            let h = if cs.overlap_score == 0 {
                4.0
            } else {
                ((cs.overlap_score as f32 / max_score) * chart_h).max(8.0)
            };
            let bar_rect = Rect::from_min_max(
                Pos2::new(x0, chart_bottom - h),
                Pos2::new(x0 + bw, chart_bottom),
            );
            let col = if cs.overlap_score >= 220 {
                Color32::from_rgb(248, 113, 113)
            } else if cs.overlap_score >= 90 {
                Color32::from_rgb(250, 204, 21)
            } else {
                Color32::from_rgb(74, 222, 128)
            };
            p.rect_filled(bar_rect, CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, col);

            if cs.ap_count > 0 {
                p.text(
                    Pos2::new(bar_rect.center().x, bar_rect.top() - 10.0),
                    egui::Align2::CENTER_CENTER,
                    format!("{}", cs.ap_count),
                    FontId::proportional(12.0),
                    Color32::from_rgb(226, 232, 240),
                );
            }

            let is_non_overlap = matches!(cs.channel, 1 | 6 | 11);
            let label_col = if cs.channel == rep.best_channel {
                Color32::from_rgb(74, 222, 128)
            } else if is_non_overlap {
                Color32::from_rgb(56, 189, 248)
            } else {
                Color32::from_rgb(148, 163, 184)
            };
            p.text(
                Pos2::new(bar_rect.center().x, chart_bottom + 14.0),
                egui::Align2::CENTER_CENTER,
                format!("{}", cs.channel),
                FontId::proportional(if is_non_overlap { 14.0 } else { 12.0 }),
                label_col,
            );
            if cs.channel == rep.best_channel {
                p.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(bar_rect.left(), chart_bottom + 24.0),
                        Vec2::new(bw, 3.0),
                    ),
                    1.5,
                    Color32::from_rgb(74, 222, 128),
                );
            }

            if let Some(hp) = hover_pos {
                let col_hit = Rect::from_min_max(
                    Pos2::new(x0 - 2.0, chart_top),
                    Pos2::new(x0 + bw + 2.0, chart_bottom + 24.0),
                );
                if col_hit.contains(hp) {
                    hovered_ch = Some(cs);
                }
            }
        }

        if let Some(cs) = hovered_ch {
            egui::show_tooltip_at_pointer(
                ui.ctx(),
                ui.layer_id(),
                egui::Id::new("ch_tooltip"),
                |ui| {
                    ui.strong(format!("Channel {} ({} MHz)", cs.channel, 2407 + cs.channel * 5));
                    ui.label(format!("Direct APs: {}", cs.ap_count));
                    ui.label(format!("Overlapping APs: {}", cs.overlapping_aps));
                    ui.label(format!("Overlap Score: {}", cs.overlap_score));
                    if cs.ap_count > 0 {
                        ui.label(format!("Peak RSSI: {} dBm", cs.max_rssi));
                    }
                },
            );
        }
    });
}

// ---------------------------------------------------------------------------
// 4. HD 2.4 GHz RF Spectrum Waterfall View
// ---------------------------------------------------------------------------

fn interp_13(row: &[u32; 13], x: usize, width: usize) -> f32 {
    let pos = (x as f32 / (width.saturating_sub(1).max(1)) as f32) * 12.0;
    let i0 = (pos.floor() as usize).min(12);
    let i1 = (i0 + 1).min(12);
    let t = pos - i0 as f32;
    row[i0] as f32 * (1.0 - t) + row[i1] as f32 * t
}

fn draw_hd_waterfall(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    st: &SharedState,
    ui_state: &mut ViewUiState,
    worker: &WorkerHandle,
) {
    ui.horizontal(|ui| {
        ui.heading(RichText::new("2.4 GHz SDR Spectrum Waterfall").size(22.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Sweep Now").clicked() {
                worker.send(UiCommand::ScanWifi);
            }
            if let Some(rep) = &st.channels {
                ui.label(
                    RichText::new(format!("BEST: Ch {}  |  {} APs", rep.best_channel, rep.total_aps))
                        .strong()
                        .color(Color32::from_rgb(74, 222, 128)),
                );
            }
        });
    });
    ui.add_space(8.0);

    if st.waterfall.is_empty() {
        card_frame().show(ui, |ui| {
            ui.label("Accumulating 2.4 GHz RF sweeps... click 'Sweep Now' or wait 2s.");
        });
        return;
    }

    let peak = st
        .waterfall
        .iter()
        .flat_map(|r| r.iter())
        .copied()
        .max()
        .unwrap_or(240)
        .max(240) as f32;

    // Rebuild waterfall ColorImage texture only when new sweep arrives.
    let top_row = st.waterfall[0];
    if ui_state.wf_texture.is_none()
        || ui_state.wf_last_len != st.waterfall.len()
        || ui_state.wf_last_top != top_row
    {
        let tex_w = 390usize;
        let tex_h = 120usize;
        let mut pixels = vec![Color32::from_rgb(8, 12, 22); tex_w * tex_h];
        for (r_idx, row) in st.waterfall.iter().take(tex_h).enumerate() {
            for x in 0..tex_w {
                let e = interp_13(row, x, tex_w);
                let norm = ((e / peak) * 255.0).clamp(0.0, 255.0) as u8;
                pixels[r_idx * tex_w + x] = waterfall_color(norm);
            }
        }
        let img = ColorImage {
            size: [tex_w, tex_h],
            pixels,
        };
        if let Some(tex) = &mut ui_state.wf_texture {
            tex.set(img, TextureOptions::LINEAR);
        } else {
            ui_state.wf_texture =
                Some(ctx.load_texture("hd_waterfall", img, TextureOptions::LINEAR));
        }
        ui_state.wf_last_len = st.waterfall.len();
        ui_state.wf_last_top = top_row;
    }

    card_frame().show(ui, |ui| {
        let avail_w = ui.available_width().max(400.0);

        // 1. Live instantaneous spectrum trace on top (75 px tall)
        let (spec_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 72.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(spec_rect, 4.0, Color32::from_rgb(8, 12, 22));
        let steps = 156usize;
        let mut pts = Vec::with_capacity(steps);
        for i in 0..steps {
            let e = interp_13(&top_row, i, steps);
            let frac = (e / peak).clamp(0.0, 1.0);
            let x = spec_rect.left() + (i as f32 / (steps - 1) as f32) * spec_rect.width();
            let y = spec_rect.bottom() - 4.0 - frac * (spec_rect.height() - 10.0);
            pts.push(Pos2::new(x, y));
            p.line_segment(
                [Pos2::new(x, spec_rect.bottom() - 2.0), Pos2::new(x, y)],
                Stroke::new(
                    (spec_rect.width() / steps as f32).ceil(),
                    Color32::from_rgb(16, 48, 82),
                ),
            );
        }
        for w in pts.windows(2) {
            let frac = ((spec_rect.bottom() - w[0].y) / spec_rect.height()).clamp(0.0, 1.0);
            p.line_segment([w[0], w[1]], Stroke::new(2.2_f32, waterfall_color((frac * 255.0) as u8)));
        }

        ui.add_space(4.0);

        // 2. Thermal Waterfall texture (230 px tall)
        if let Some(tex) = &ui_state.wf_texture {
            let (wf_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 220.0), Sense::hover());
            ui.painter().image(
                tex.id(),
                wf_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            // Channel vertical guide lines for 1, 6, 11
            for ch in [1u32, 6, 11] {
                let x = wf_rect.left() + ((ch - 1) as f32 / 12.0) * wf_rect.width();
                ui.painter().line_segment(
                    [Pos2::new(x, wf_rect.top()), Pos2::new(x, wf_rect.bottom())],
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 45)),
                );
            }
        }

        // 3. Channel 1..13 axis + heatmap legend
        let (axis_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 24.0), Sense::hover());
        let best_ch = st.channels.as_ref().map(|c| c.best_channel).unwrap_or(0);
        for ch in 1u32..=13 {
            let x = axis_rect.left() + ((ch - 1) as f32 / 12.0) * axis_rect.width();
            let col = if ch == best_ch {
                Color32::from_rgb(74, 222, 128)
            } else if matches!(ch, 1 | 6 | 11) {
                Color32::from_rgb(56, 189, 248)
            } else {
                Color32::from_rgb(148, 163, 184)
            };
            ui.painter().text(
                Pos2::new(x.clamp(axis_rect.left() + 8.0, axis_rect.right() - 10.0), axis_rect.center().y),
                egui::Align2::CENTER_CENTER,
                format!("{ch}"),
                FontId::proportional(if matches!(ch, 1 | 6 | 11) { 13.0 } else { 11.0 }),
                col,
            );
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.weak(format!("{} sweeps buffered  |  Scale:", st.waterfall.len()));
            let (leg_rect, _) = ui.allocate_exact_size(Vec2::new(140.0, 10.0), Sense::hover());
            for i in 0..70 {
                let x = leg_rect.left() + (i as f32 / 70.0) * leg_rect.width();
                let v = ((i * 255) / 69) as u8;
                ui.painter().line_segment(
                    [Pos2::new(x, leg_rect.top()), Pos2::new(x, leg_rect.bottom())],
                    Stroke::new(2.2_f32, waterfall_color(v)),
                );
            }
            ui.weak("Quiet -> Congested");
        });
    });
}

// ---------------------------------------------------------------------------
// 5. HD Wi-Fi APs Table View + Physical-Radio Multi-BSSID Grouping
// ---------------------------------------------------------------------------

pub struct PhysicalRadioGroup<'a> {
    pub channel: u32,
    pub radio_label: String,
    pub peak_rssi: i32,
    pub aps: Vec<&'a ApInfo>,
}

pub fn parse_mac(bssid: &str) -> Option<[u8; 6]> {
    let mut out = [0u8; 6];
    let mut parts = bssid.split(':');
    for slot in &mut out {
        let hex = parts.next()?;
        if hex.len() != 2 {
            return None;
        }
        *slot = u8::from_str_radix(hex, 16).ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out)
}

/// Returns true when two BSSIDs on the same channel belong to the same physical
/// 2.4 GHz radio (matching real-world vendor virtual-BSSID allocation patterns).
pub fn same_physical_radio(a_ch: u32, a: [u8; 6], b_ch: u32, b: [u8; 6]) -> bool {
    if a_ch != b_ch {
        return false;
    }
    // Pattern 1: Same first 5 octets + same upper nibble on last octet (e.g. AA:BB:CC:DD:EE:4x).
    if a[..5] == b[..5] && (a[5] & 0xF0) == (b[5] & 0xF0) {
        return true;
    }
    // Pattern 2: Same trailing 5 octets; only first octet local-admin/VAP nibble varies
    // (Qualcomm/Broadcom/Eero/Ubiquiti virtual APs, e.g. 00:11:22:33:44:55 & 06:11:22:33:44:55).
    if a[1..6] == b[1..6] && (a[0] & 0x01) == (b[0] & 0x01) {
        return true;
    }
    // Pattern 3: Primary VAP is global-admin and guest/IoT VAPs flip local-admin bit (0x02)
    // while stepping the last nibble on the same middle 4 octets.
    if (a[0] & 0xFD) == (b[0] & 0xFD) && a[1..5] == b[1..5] && (a[5] & 0xF0) == (b[5] & 0xF0) {
        return true;
    }
    false
}

/// Groups virtual BSSIDs sharing one physical radio on the same channel.
pub fn group_physical_radios<'a>(aps: &'a [ApInfo]) -> Vec<PhysicalRadioGroup<'a>> {
    let n = aps.len();
    let macs: Vec<Option<[u8; 6]>> = aps.iter().map(|a| parse_mac(&a.bssid)).collect();
    let mut parent: Vec<usize> = (0..n).collect();

    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }

    for i in 0..n {
        let Some(ma) = macs[i] else { continue };
        for j in (i + 1)..n {
            let Some(mb) = macs[j] else { continue };
            if same_physical_radio(aps[i].channel, ma, aps[j].channel, mb) {
                let ri = find(&mut parent, i);
                let rj = find(&mut parent, j);
                if ri != rj {
                    parent[rj] = ri;
                }
            }
        }
    }

    let mut buckets: std::collections::BTreeMap<usize, Vec<&'a ApInfo>> =
        std::collections::BTreeMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        buckets.entry(r).or_default().push(&aps[i]);
    }

    let mut groups: Vec<PhysicalRadioGroup<'a>> = buckets
        .into_values()
        .map(|mut members| {
            members.sort_by(|a, b| b.rssi.cmp(&a.rssi));
            let ch = members[0].channel;
            let peak_rssi = members[0].rssi;
            let radio_label = if members.len() == 1 {
                members[0].bssid.clone()
            } else if let (Some(m0), Some(m1)) =
                (parse_mac(&members[0].bssid), parse_mac(&members[1].bssid))
            {
                if m0[1..6] == m1[1..6] {
                    format!(
                        "*:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                        m0[1], m0[2], m0[3], m0[4], m0[5]
                    )
                } else {
                    format!(
                        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:x}*",
                        m0[0] & 0xFD,
                        m0[1],
                        m0[2],
                        m0[3],
                        m0[4],
                        m0[5] >> 4
                    )
                }
            } else {
                members[0].bssid.clone()
            };
            PhysicalRadioGroup {
                channel: ch,
                radio_label,
                peak_rssi,
                aps: members,
            }
        })
        .collect();

    groups.sort_by(|a, b| b.peak_rssi.cmp(&a.peak_rssi).then(b.aps.len().cmp(&a.aps.len())));
    groups
}

pub fn guess_security_k(security: &str) -> u8 {
    let s = security.to_uppercase();
    if s.contains("OPEN") || s.contains("NONE") {
        0
    } else if s.contains("SAE") && !s.contains("PSK") {
        5 // WIFI_SECURITY_TYPE_SAE_AUTO
    } else if s.contains("SHA256") {
        2 // WIFI_SECURITY_TYPE_PSK_SHA256
    } else if s == "WPA-PSK" {
        9 // WIFI_SECURITY_TYPE_WPA_PSK
    } else {
        1 // WIFI_SECURITY_TYPE_PSK (WPA2-PSK, works for WPA2 & WPA2/WPA3 mixed)
    }
}

fn security_k_label(k: u8) -> &'static str {
    match k {
        0 => "Open (None)",
        1 => "WPA2-PSK",
        2 => "WPA2-PSK-SHA256",
        3 => "WPA3-SAE (HNP)",
        5 => "WPA3-SAE (Auto)",
        9 => "WPA-PSK (Legacy)",
        _ => "WPA2-PSK",
    }
}

fn draw_wifi_connect_card(
    ui: &mut egui::Ui,
    st: &SharedState,
    ui_state: &mut ViewUiState,
    worker: &WorkerHandle,
) {
    let accent = Color32::from_rgb(56, 189, 248);
    egui::Frame::new()
        .fill(Color32::from_rgb(16, 30, 46))
        .stroke(Stroke::new(1.2_f32, accent))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Connect to Wi-Fi Network")
                        .strong()
                        .size(15.0)
                        .color(accent),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("✕ Close").clicked() {
                        ui_state.connect_open = false;
                        ui_state.connect_password.clear();
                    }
                });
            });
            ui.add_space(6.0);

            let mut submit = false;
            ui.horizontal_wrapped(|ui| {
                ui.label("SSID:");
                ui.add(
                    egui::TextEdit::singleline(&mut ui_state.connect_ssid)
                        .hint_text("Network name")
                        .desired_width(180.0),
                );
                ui.label("Security:");
                egui::ComboBox::from_id_salt("wifi_sec_combo")
                    .selected_text(security_k_label(ui_state.connect_security_k))
                    .width(145.0)
                    .show_ui(ui, |ui| {
                        for k in [1u8, 0, 5, 2, 3, 9] {
                            ui.selectable_value(
                                &mut ui_state.connect_security_k,
                                k,
                                security_k_label(k),
                            );
                        }
                    });
            });

            if ui_state.connect_security_k != 0 {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Password:");
                    let pass_resp = ui.add(
                        egui::TextEdit::singleline(&mut ui_state.connect_password)
                            .password(!ui_state.connect_show_pass)
                            .hint_text("Enter Wi-Fi passphrase")
                            .desired_width(220.0),
                    );
                    if pass_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        submit = true;
                    }
                    ui.checkbox(&mut ui_state.connect_show_pass, "Show");
                });
            }

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let can_connect = st.connected
                    && !ui_state.connect_ssid.trim().is_empty()
                    && (ui_state.connect_security_k == 0 || !ui_state.connect_password.is_empty());
                ui.add_enabled_ui(can_connect, |ui| {
                    if ui
                        .button(
                            RichText::new("Connect Now")
                                .strong()
                                .color(Color32::from_rgb(74, 222, 128)),
                        )
                        .clicked()
                    {
                        submit = true;
                    }
                });
                if ui.button("Cancel").clicked() {
                    ui_state.connect_open = false;
                    ui_state.connect_password.clear();
                }
                if let Some(ref note) = st.wifi_notice {
                    ui.label(RichText::new(note).small().color(Color32::from_rgb(148, 163, 184)));
                }
            });

            if submit && !ui_state.connect_ssid.trim().is_empty() {
                worker.send(UiCommand::ConnectWifi {
                    ssid: ui_state.connect_ssid.trim().to_string(),
                    password: ui_state.connect_password.clone(),
                    security_k: ui_state.connect_security_k,
                });
                ui_state.connect_password.clear();
                ui_state.connect_open = false;
            }
        });
}

fn draw_hd_aps(
    ui: &mut egui::Ui,
    st: &SharedState,
    ui_state: &mut ViewUiState,
    worker: &WorkerHandle,
) -> Option<DisplayView> {
    let mut jump_to = None;
    let groups = group_physical_radios(&st.aps);
    let phys_count = groups.len();
    let connected_ssid = st
        .link
        .as_ref()
        .filter(|l| l.connected && !l.ssid.is_empty())
        .map(|l| l.ssid.as_str());

    ui.horizontal(|ui| {
        let title = if st.aps.is_empty() {
            "Nearby Wi-Fi Access Points (0)".to_string()
        } else {
            format!(
                "Nearby Wi-Fi Access Points ({} SSIDs on {} physical radios)",
                st.aps.len(),
                phys_count
            )
        };
        ui.heading(RichText::new(title).size(20.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Scan Wi-Fi").clicked() {
                worker.send(UiCommand::ScanWifi);
            }
            if connected_ssid.is_some() {
                if ui.button("Disconnect Wi-Fi").clicked() {
                    worker.send(UiCommand::DisconnectWifi);
                }
            } else if ui.button("Connect Hidden...").clicked() {
                ui_state.connect_ssid.clear();
                ui_state.connect_password.clear();
                ui_state.connect_security_k = 1;
                ui_state.connect_open = true;
            }
            ui.checkbox(&mut ui_state.group_by_radio, "Group by Radio");
            ui.add(
                egui::TextEdit::singleline(&mut ui_state.ap_filter)
                    .hint_text("Filter SSID / BSSID...")
                    .desired_width(150.0),
            );
        });
    });
    ui.add_space(6.0);

    if let Some(ssid) = connected_ssid {
        let ip = st
            .link
            .as_ref()
            .map(|l| l.ipv4.as_str())
            .unwrap_or("");
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "● Connected to {ssid}{}",
                    if ip.is_empty() {
                        String::new()
                    } else {
                        format!("  ({ip})")
                    }
                ))
                .small()
                .strong()
                .color(Color32::from_rgb(74, 222, 128)),
            );
        });
        ui.add_space(4.0);
    } else if let Some(ref note) = st.wifi_notice {
        ui.label(RichText::new(note).small().color(Color32::from_rgb(56, 189, 248)));
        ui.add_space(4.0);
    }

    if ui_state.connect_open {
        draw_wifi_connect_card(ui, st, ui_state, worker);
        ui.add_space(8.0);
    }

    if st.aps.is_empty() {
        card_frame().show(ui, |ui| {
            ui.label("No APs scanned yet in this GUI session — click 'Scan Wi-Fi' to pull the full 48-AP list.");
        });
        return None;
    }

    // Diagnostic tip banner whenever any physical radio broadcasts >= 4 virtual SSIDs!
    let heavy_radios: Vec<&PhysicalRadioGroup> =
        groups.iter().filter(|g| g.aps.len() >= 4).collect();
    if !heavy_radios.is_empty() {
        let worst = heavy_radios.iter().map(|g| g.aps.len()).max().unwrap_or(4);
        let accent = if worst >= 6 {
            Color32::from_rgb(248, 113, 113)
        } else {
            Color32::from_rgb(250, 204, 21)
        };
        egui::Frame::new()
            .fill(accent.linear_multiply(0.12))
            .stroke(Stroke::new(1.0_f32, accent))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                for g in &heavy_radios {
                    let est_airtime = (g.aps.len() as f32 * 2.7).round() as u32;
                    let sample_ssids: Vec<&str> = g
                        .aps
                        .iter()
                        .take(4)
                        .map(|a| {
                            if a.hidden || a.ssid.is_empty() {
                                "<hidden>"
                            } else {
                                a.ssid.as_str()
                            }
                        })
                        .collect();
                    ui.label(
                        RichText::new(format!(
                            "⚠ High SSID beacon overhead ({} SSIDs on 1 physical radio • Ch {} • {} • ~{}% idle airtime)",
                            g.aps.len(),
                            g.channel,
                            g.radio_label,
                            est_airtime
                        ))
                        .strong()
                        .color(accent),
                    );
                    ui.label(
                        RichText::new(format!(
                            "   SSIDs: {}{} — Each 2.4 GHz SSID sends ~10 beacons/s at legacy 1 Mbps; consolidating unused SSIDs speeds up Ch {}.",
                            sample_ssids.join(", "),
                            if g.aps.len() > 4 { ", ..." } else { "" },
                            g.channel
                        ))
                        .small()
                        .weak(),
                    );
                }
            });
        ui.add_space(8.0);
    }

    let filter_lc = ui_state.ap_filter.to_lowercase();

    // Permanent multi-target Wi-Fi Cell Finder bar (writes /SD:/track_wifi.txt)
    card_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("📡 Wi-Fi Cell Finder:")
                    .strong()
                    .color(Color32::from_rgb(251, 146, 60)),
            );
            ui.label(
                RichText::new(format!("{} selected", ui_state.selected_wifi_cells.len()))
                    .monospace()
                    .small(),
            );
            ui.separator();
            ui.selectable_value(&mut ui_state.cell_env, DistanceEnv::Open, "Open");
            ui.selectable_value(&mut ui_state.cell_env, DistanceEnv::Indoor, "Indoor");
            ui.selectable_value(&mut ui_state.cell_env, DistanceEnv::Dense, "Dense");
            ui.checkbox(&mut ui_state.cell_autostart, "Auto-start");
            let can_save = !ui_state.selected_wifi_cells.is_empty();
            if ui
                .add_enabled(
                    can_save,
                    egui::Button::new(
                        RichText::new("💾 Save to SD (track_wifi.txt)")
                            .color(Color32::from_rgb(74, 222, 128)),
                    ),
                )
                .clicked()
            {
                let env_str = match ui_state.cell_env {
                    DistanceEnv::Open => "open",
                    DistanceEnv::Dense => "dense",
                    DistanceEnv::Indoor => "indoor",
                };
                let label = if ui_state.selected_wifi_cells.len() > 1 {
                    "WiFi Cells"
                } else {
                    "WiFi Hunt"
                };
                let mut content = String::from("# T-Dongle S3 Cell Finder (Studio)\n");
                for t in &ui_state.selected_wifi_cells {
                    content.push_str(&format!("target={t}\n"));
                }
                content.push_str(&format!("label={label}\nenv={env_str}\n"));
                if ui_state.cell_autostart {
                    content.push_str("autostart=1\n");
                }
                worker.send(UiCommand::SdWriteFile {
                    path: "track_wifi.txt".to_string(),
                    content,
                });
            }
            if ui.small_button("Clear SD").clicked() {
                worker.send(UiCommand::SdDeleteFile("track_wifi.txt".to_string()));
            }
            if !ui_state.selected_wifi_cells.is_empty() && ui.small_button("Uncheck All").clicked() {
                ui_state.selected_wifi_cells.clear();
            }
        });
    });
    ui.add_space(6.0);

    if ui_state.group_by_radio {
        egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
            for (g_idx, g) in groups.iter().enumerate() {
                let matching: Vec<&ApInfo> = g
                    .aps
                    .iter()
                    .copied()
                    .filter(|ap| {
                        let name = if ap.hidden || ap.ssid.is_empty() {
                            "<hidden>"
                        } else {
                            ap.ssid.as_str()
                        };
                        filter_lc.is_empty()
                            || name.to_lowercase().contains(&filter_lc)
                            || ap.bssid.to_lowercase().contains(&filter_lc)
                    })
                    .collect();
                if matching.is_empty() {
                    continue;
                }

                card_frame().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(format!("Radio #{}  •  Ch {}", g_idx + 1, g.channel));
                        ui.label(RichText::new(&g.radio_label).monospace().small().weak());
                        ui.separator();
                        ui.label(
                            RichText::new(format!("Peak {} dBm", g.peak_rssi))
                                .monospace()
                                .color(rssi_color(g.peak_rssi)),
                        );
                        ui.separator();
                        let badge_col = if g.aps.len() >= 6 {
                            Color32::from_rgb(248, 113, 113)
                        } else if g.aps.len() >= 4 {
                            Color32::from_rgb(250, 204, 21)
                        } else if g.aps.len() > 1 {
                            Color32::from_rgb(56, 189, 248)
                        } else {
                            Color32::from_rgb(148, 163, 184)
                        };
                        let badge_txt = if g.aps.len() >= 4 {
                            format!(
                                "{} virtual SSIDs • HIGH BEACON OVERHEAD (~{}% airtime)",
                                g.aps.len(),
                                (g.aps.len() as f32 * 2.7).round() as u32
                            )
                        } else if g.aps.len() > 1 {
                            format!("{} virtual SSIDs on 1 radio", g.aps.len())
                        } else {
                            "1 SSID".to_string()
                        };
                        ui.label(RichText::new(badge_txt).small().strong().color(badge_col));
                    });

                    ui.add_space(4.0);
                    egui::Grid::new(format!("radio_grp_{g_idx}"))
                        .num_columns(8)
                        .striped(true)
                        .spacing([12.0, 5.0])
                        .show(ui, |ui| {
                            for ap in matching {
                                let name = if ap.hidden || ap.ssid.is_empty() {
                                    "<hidden>"
                                } else {
                                    ap.ssid.as_str()
                                };
                                let cell_key = if !ap.hidden && !ap.ssid.is_empty() {
                                    ap.ssid.clone()
                                } else {
                                    ap.bssid.clone()
                                };
                                let mut sel = ui_state.selected_wifi_cells.contains(&cell_key);
                                if ui.checkbox(&mut sel, "").changed() {
                                    if sel {
                                        ui_state.selected_wifi_cells.insert(cell_key);
                                    } else {
                                        ui_state.selected_wifi_cells.remove(&cell_key);
                                    }
                                }
                                let is_connected_ap = connected_ssid
                                    .map(|s| !ap.hidden && s == ap.ssid)
                                    .unwrap_or(false);
                                ui.strong(name);
                                draw_rssi_bar(ui, ap.rssi, 64.0);
                                ui.label(
                                    RichText::new(format!("{} dBm", ap.rssi))
                                        .monospace()
                                        .color(rssi_color(ap.rssi)),
                                );
                                ui.label(RichText::new(&ap.bssid).monospace().small().weak());
                                ui.label(RichText::new(&ap.security).small());
                                if is_connected_ap {
                                    ui.label(
                                        RichText::new("Connected ✓")
                                            .small()
                                            .strong()
                                            .color(Color32::from_rgb(74, 222, 128)),
                                    );
                                } else if ui
                                    .small_button(
                                        RichText::new("Connect")
                                            .color(Color32::from_rgb(74, 222, 128)),
                                    )
                                    .clicked()
                                {
                                    ui_state.connect_ssid =
                                        if ap.hidden { String::new() } else { ap.ssid.clone() };
                                    ui_state.connect_password.clear();
                                    ui_state.connect_security_k = guess_security_k(&ap.security);
                                    ui_state.connect_open = true;
                                }
                                let is_locked = ui_state.dist_kind == DistanceTargetKind::Wifi
                                    && !ui_state.dist_target.is_empty()
                                    && (ui_state.dist_target.eq_ignore_ascii_case(&ap.bssid)
                                        || (!ap.ssid.is_empty()
                                            && ui_state.dist_target.eq_ignore_ascii_case(&ap.ssid)));
                                let btn_text = if is_locked {
                                    RichText::new("Tracking ✓")
                                        .strong()
                                        .color(Color32::from_rgb(74, 222, 128))
                                } else {
                                    RichText::new("Track").color(Color32::from_rgb(56, 189, 248))
                                };
                                if ui.small_button(btn_text).clicked() {
                                    // Lock by exact BSSID so mesh APs sharing an SSID don't jump!
                                    let target = ap.bssid.clone();
                                    ui_state.dist_kind = DistanceTargetKind::Wifi;
                                    ui_state.dist_target = target.clone();
                                    worker.send(UiCommand::SetDistanceConfig {
                                        kind: DistanceTargetKind::Wifi,
                                        target,
                                        env: ui_state.dist_env,
                                        tx_power_1m_dbm: ui_state.dist_tx_p1m,
                                    });
                                    worker.send(UiCommand::SetView(DisplayView::Distance));
                                    jump_to = Some(DisplayView::Distance);
                                }
                                ui.end_row();
                            }
                        });
                });
                ui.add_space(6.0);
            }
        });
    } else {
        card_frame().show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                egui::Grid::new("aps_table")
                    .num_columns(9)
                    .striped(true)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        for h in [
                            "Cell", "SSID", "Ch", "Signal", "RSSI", "BSSID", "Security", "Wi-Fi",
                            "Radar",
                        ] {
                            ui.strong(h);
                        }
                        ui.end_row();

                        for ap in &st.aps {
                            let name = if ap.hidden || ap.ssid.is_empty() {
                                "<hidden>"
                            } else {
                                ap.ssid.as_str()
                            };
                            if !filter_lc.is_empty()
                                && !name.to_lowercase().contains(&filter_lc)
                                && !ap.bssid.to_lowercase().contains(&filter_lc)
                            {
                                continue;
                            }
                            let cell_key = if !ap.hidden && !ap.ssid.is_empty() {
                                ap.ssid.clone()
                            } else {
                                ap.bssid.clone()
                            };
                            let mut sel = ui_state.selected_wifi_cells.contains(&cell_key);
                            if ui.checkbox(&mut sel, "").changed() {
                                if sel {
                                    ui_state.selected_wifi_cells.insert(cell_key);
                                } else {
                                    ui_state.selected_wifi_cells.remove(&cell_key);
                                }
                            }
                            let is_connected_ap = connected_ssid
                                .map(|s| !ap.hidden && s == ap.ssid)
                                .unwrap_or(false);
                            ui.strong(name);
                            ui.label(format!("{}", ap.channel));
                            draw_rssi_bar(ui, ap.rssi, 64.0);
                            ui.label(
                                RichText::new(format!("{} dBm", ap.rssi))
                                    .monospace()
                                    .color(rssi_color(ap.rssi)),
                            );
                            ui.label(RichText::new(&ap.bssid).monospace().small().weak());
                            ui.label(RichText::new(&ap.security).small());
                            if is_connected_ap {
                                ui.label(
                                    RichText::new("Connected ✓")
                                        .small()
                                        .strong()
                                        .color(Color32::from_rgb(74, 222, 128)),
                                );
                            } else if ui
                                .small_button(
                                    RichText::new("Connect")
                                        .color(Color32::from_rgb(74, 222, 128)),
                                )
                                .clicked()
                            {
                                ui_state.connect_ssid =
                                    if ap.hidden { String::new() } else { ap.ssid.clone() };
                                ui_state.connect_password.clear();
                                ui_state.connect_security_k = guess_security_k(&ap.security);
                                ui_state.connect_open = true;
                            }
                            let is_locked = ui_state.dist_kind == DistanceTargetKind::Wifi
                                && !ui_state.dist_target.is_empty()
                                && ui_state.dist_target.eq_ignore_ascii_case(&ap.bssid);
                            let btn_text = if is_locked {
                                RichText::new("Tracking ✓")
                                    .strong()
                                    .color(Color32::from_rgb(74, 222, 128))
                            } else {
                                RichText::new("Track").color(Color32::from_rgb(56, 189, 248))
                            };
                            if ui.small_button(btn_text).clicked() {
                                let target = ap.bssid.clone();
                                ui_state.dist_kind = DistanceTargetKind::Wifi;
                                ui_state.dist_target = target.clone();
                                worker.send(UiCommand::SetDistanceConfig {
                                    kind: DistanceTargetKind::Wifi,
                                    target,
                                    env: ui_state.dist_env,
                                    tx_power_1m_dbm: ui_state.dist_tx_p1m,
                                });
                                worker.send(UiCommand::SetView(DisplayView::Distance));
                                jump_to = Some(DisplayView::Distance);
                            }
                            ui.end_row();
                        }
                    });
            });
        });
    }
    jump_to
}

// ---------------------------------------------------------------------------
// 6. HD Link Quality & LAN Scanner View
// ---------------------------------------------------------------------------

fn draw_hd_link(
    ui: &mut egui::Ui,
    st: &SharedState,
    ui_state: &mut ViewUiState,
    worker: &WorkerHandle,
) {
    let is_connected = st.link.as_ref().map(|l| l.connected).unwrap_or(false);
    ui.horizontal(|ui| {
        ui.heading(RichText::new("Link Quality & LAN Interrogator").size(22.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Scan /24 LAN").clicked() {
                worker.send(UiCommand::ScanLan);
            }
            if is_connected {
                if ui.button("Disconnect Wi-Fi").clicked() {
                    worker.send(UiCommand::DisconnectWifi);
                }
            } else if ui.button("Connect to Wi-Fi...").clicked() {
                ui_state.connect_open = !ui_state.connect_open;
            }
        });
    });
    ui.add_space(6.0);

    if ui_state.connect_open && !is_connected {
        // Quick dropdown from scanned SSIDs right above the Connect form
        if !st.aps.is_empty() {
            ui.horizontal(|ui| {
                ui.label("Pick scanned SSID:");
                egui::ComboBox::from_id_salt("link_pick_ssid")
                    .selected_text(if ui_state.connect_ssid.is_empty() {
                        "Choose network..."
                    } else {
                        &ui_state.connect_ssid
                    })
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        let mut seen = std::collections::HashSet::new();
                        for a in &st.aps {
                            if a.hidden || a.ssid.is_empty() || !seen.insert(a.ssid.clone()) {
                                continue;
                            }
                            let lbl = format!("{}  ({} dBm, {})", a.ssid, a.rssi, a.security);
                            if ui.selectable_label(ui_state.connect_ssid == a.ssid, lbl).clicked() {
                                ui_state.connect_ssid = a.ssid.clone();
                                ui_state.connect_security_k = guess_security_k(&a.security);
                            }
                        }
                    });
            });
            ui.add_space(4.0);
        }
        draw_wifi_connect_card(ui, st, ui_state, worker);
        ui.add_space(8.0);
    }

    // Live RSSI time-series plot
    card_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            if let Some(lq) = &st.link {
                if lq.connected {
                    ui.label(
                        RichText::new(format!("{}  (Ch {})", lq.ssid, lq.channel))
                            .strong()
                            .size(16.0),
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(format!("{} dBm", lq.rssi))
                            .strong()
                            .color(rssi_color(lq.rssi)),
                    );
                    ui.separator();
                    ui.label(format!("IP: {}  |  GW: {}", lq.ipv4, lq.gateway));
                    if lq.gateway_rtt_ms >= 0 {
                        ui.separator();
                        ui.label(format!("GW RTT: {} ms", lq.gateway_rtt_ms));
                    }
                } else {
                    ui.weak("Not associated to Wi-Fi — tracking peak visible AP RSSI");
                }
            }
        });
        ui.add_space(6.0);

        let desired = Vec2::new(ui.available_width().max(380.0), 150.0);
        let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 6.0, Color32::from_rgb(10, 14, 22));

        let y_for_rssi = |rssi: f32| -> f32 {
            let frac = ((rssi + 95.0) / 65.0).clamp(0.0, 1.0);
            rect.bottom() - 10.0 - frac * (rect.height() - 20.0)
        };

        for (dbm, label, col) in [
            (-60.0f32, "-60 dBm (Good)", Color32::from_rgba_unmultiplied(74, 222, 128, 90)),
            (-75.0f32, "-75 dBm (Fair)", Color32::from_rgba_unmultiplied(250, 204, 21, 90)),
        ] {
            let y = y_for_rssi(dbm);
            p.line_segment(
                [Pos2::new(rect.left() + 6.0, y), Pos2::new(rect.right() - 6.0, y)],
                Stroke::new(1.0_f32, col),
            );
            p.text(
                Pos2::new(rect.left() + 10.0, y - 8.0),
                egui::Align2::LEFT_CENTER,
                label,
                FontId::proportional(10.0),
                col,
            );
        }

        if st.rssi_history.len() >= 2 {
            let n = st.rssi_history.len();
            let mut pts = Vec::with_capacity(n);
            for (i, &r) in st.rssi_history.iter().enumerate() {
                let x = rect.left() + 8.0 + (i as f32 / (n - 1) as f32) * (rect.width() - 16.0);
                pts.push((Pos2::new(x, y_for_rssi(r as f32)), r));
            }
            for w in pts.windows(2) {
                p.line_segment([w[0].0, w[1].0], Stroke::new(2.5_f32, rssi_color(w[1].1)));
            }
        }
    });

    ui.add_space(10.0);
    card_frame().show(ui, |ui| {
        ui.strong(format!("Discovered LAN Hosts ({})", st.lan_hosts.len()));
        ui.add_space(6.0);
        if st.lan_hosts.is_empty() {
            ui.weak("Connect to Wi-Fi (via Shell below) and click 'Scan /24 LAN' to discover devices.");
        } else {
            egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                egui::Grid::new("lan_hosts_grid")
                    .num_columns(4)
                    .striped(true)
                    .spacing([18.0, 5.0])
                    .show(ui, |ui| {
                        for h in ["IPv4", "MAC", "Role", "ICMP RTT"] {
                            ui.strong(h);
                        }
                        ui.end_row();
                        for host in &st.lan_hosts {
                            ui.monospace(&host.ip);
                            ui.monospace(&host.mac);
                            ui.label(if host.is_gateway { "Gateway" } else { "Host" });
                            ui.label(if host.icmp_reply && host.rtt_ms >= 0 {
                                format!("{} ms", host.rtt_ms)
                            } else {
                                "ARP only".into()
                            });
                            ui.end_row();
                        }
                    });
            });
        }
    });
}

// ---------------------------------------------------------------------------
// 7. HD Distance / RF Proximity Radar + Excited BLE Device Finder Companion
// ---------------------------------------------------------------------------

/// Computes a continuous 0.0 (cold/far) -> 1.0 (hot/immediate) excitement level
/// from smoothed RSSI, proximity zone, and closer/farther trend.
fn proximity_excitement(est: Option<&DistanceEstimate>) -> f32 {
    let Some(e) = est.filter(|e| e.valid) else {
        return 0.0;
    };
    let rssi = e.rssi_ema_x10 as f32 / 10.0;
    let base = ((rssi + 92.0) / 50.0).clamp(0.0, 1.0);
    let zone_floor = match e.zone.as_str() {
        "immediate" => 0.88_f32,
        "near" => 0.62_f32,
        "mid" => 0.34_f32,
        _ => 0.10_f32,
    };
    let trend_bonus = match e.trend.as_str() {
        "closer" => 0.10_f32,
        "farther" => -0.08_f32,
        _ => 0.0_f32,
    };
    (base.max(zone_floor) + trend_bonus).clamp(0.0, 1.0)
}

fn hot_cold_color(excite: f32) -> Color32 {
    if excite >= 0.82 {
        Color32::from_rgb(74, 222, 128) // neon green: FOUND IT!
    } else if excite >= 0.58 {
        Color32::from_rgb(45, 212, 191) // bright teal: HOT!
    } else if excite >= 0.32 {
        Color32::from_rgb(250, 204, 21) // warm yellow
    } else if excite > 0.01 {
        Color32::from_rgb(96, 165, 250) // cool blue
    } else {
        Color32::from_rgb(148, 163, 184) // searching gray
    }
}

fn draw_excited_tracker_pet(
    p: &egui::Painter,
    rect: Rect,
    species: PetSpecies,
    excite: f32,
    valid: bool,
    accent: Color32,
    time_s: f64,
) {
    p.rect_filled(rect, 8.0, Color32::from_rgb(10, 14, 22));

    // Pulsing floor glow that expands & brightens as the target gets closer!
    let glow_pulse = 0.85 + 0.15 * ((time_s * (2.5 + excite as f64 * 10.0)).sin() as f32);
    let glow_r = (36.0 + excite * 44.0) * glow_pulse;
    p.circle_filled(
        Pos2::new(rect.center().x, rect.bottom() - 24.0),
        glow_r,
        accent.linear_multiply(0.08 + excite * 0.18),
    );

    // Bounce faster and higher as excitement increases!
    let bounce_freq = 2.0 + excite as f64 * 12.0;
    let bounce_amp = 2.0 + excite * 10.0;
    let bob = if excite >= 0.65 {
        // Energetic joyful hop (rectified sine)
        -(((time_s * bounce_freq).sin().abs() as f32) * bounce_amp)
    } else {
        ((time_s * bounce_freq).sin() as f32) * bounce_amp
    };
    let wiggle_x = if excite >= 0.72 {
        ((time_s * 16.0).sin() as f32) * (3.0 * (excite - 0.65) / 0.35)
    } else {
        0.0
    };

    let px = 6.5_f32;
    let ox = rect.center().x - 12.0 * px + wiggle_x;
    let oy = rect.center().y - 11.5 * px + bob;

    let sprite = if species == PetSpecies::Kitten {
        &KITTEN_SPRITE
    } else {
        &PUPPY_SPRITE
    };
    let (fur, stripe, cream, pink, outline) = if species == PetSpecies::Kitten {
        (
            Color32::from_rgb(245, 165, 66),
            Color32::from_rgb(185, 95, 28),
            Color32::from_rgb(255, 240, 210),
            Color32::from_rgb(245, 130, 165),
            Color32::from_rgb(45, 28, 18),
        )
    } else {
        (
            Color32::from_rgb(212, 162, 102),
            Color32::from_rgb(122, 74, 38),
            Color32::from_rgb(252, 238, 214),
            Color32::from_rgb(240, 135, 160),
            Color32::from_rgb(42, 26, 16),
        )
    };

    for (row, line) in sprite.iter().enumerate() {
        for (col, ch) in line.chars().enumerate() {
            let c = match ch {
                'O' => outline,
                'F' => fur,
                'S' => stripe,
                'W' => cream,
                'P' => pink,
                'E' => Color32::from_rgb(25, 20, 20),
                _ => continue,
            };
            let r = Rect::from_min_size(
                Pos2::new(ox + col as f32 * px, oy + row as f32 * px),
                Vec2::splat(px + 0.4),
            );
            p.rect_filled(r, 0.0, c);
        }
    }

    // Expressive eyes that light up with excitement!
    let eye_y = oy + 8.5 * px;
    for eye_x in [ox + 8.5 * px, ox + 15.5 * px] {
        if !valid || excite < 0.22 {
            p.line_segment(
                [Pos2::new(eye_x - 4.5, eye_y), Pos2::new(eye_x + 4.5, eye_y)],
                Stroke::new(2.4_f32, outline),
            );
        } else if excite >= 0.58 {
            p.line_segment(
                [
                    Pos2::new(eye_x - 5.0, eye_y + 2.5),
                    Pos2::new(eye_x, eye_y - 3.5),
                ],
                Stroke::new(2.6_f32, outline),
            );
            p.line_segment(
                [
                    Pos2::new(eye_x, eye_y - 3.5),
                    Pos2::new(eye_x + 5.0, eye_y + 2.5),
                ],
                Stroke::new(2.6_f32, outline),
            );
        } else {
            let look_x = ((time_s * 2.5).sin() as f32) * 1.8;
            p.circle_filled(Pos2::new(eye_x + look_x, eye_y), 4.2, outline);
            p.circle_filled(
                Pos2::new(eye_x + look_x - 1.4, eye_y - 1.4),
                1.6,
                Color32::WHITE,
            );
        }
    }

    // Rosy excited cheeks when warm/hot!
    if excite >= 0.58 {
        let blush = Color32::from_rgba_unmultiplied(244, 114, 182, (excite * 180.0) as u8);
        p.circle_filled(Pos2::new(ox + 6.2 * px, oy + 11.2 * px), 4.2, blush);
        p.circle_filled(Pos2::new(ox + 17.8 * px, oy + 11.2 * px), 4.2, blush);
    }

    // Orbiting excitement particles (sparkles, exclamation marks, hearts!)
    if !valid {
        let fy = rect.top() + 24.0 + ((time_s * 2.0).sin() as f32) * 4.0;
        p.text(
            Pos2::new(rect.right() - 28.0, fy),
            egui::Align2::CENTER_CENTER,
            "?",
            FontId::proportional(18.0),
            Color32::from_rgb(148, 163, 184),
        );
    } else if excite >= 0.80 {
        for (i, sym) in ["<3", "*", "!", "<3", "*"].iter().enumerate() {
            let ang = time_s * 2.6 + (i as f64) * 1.25;
            let rx = 74.0 + ((time_s * 5.0 + i as f64).sin() as f32) * 8.0;
            let ry = 56.0;
            let pos = Pos2::new(
                rect.center().x + (ang.cos() as f32) * rx,
                rect.center().y - 6.0 + (ang.sin() as f32) * ry,
            );
            let col = if *sym == "<3" {
                Color32::from_rgb(244, 114, 182)
            } else {
                Color32::from_rgb(250, 204, 21)
            };
            p.text(pos, egui::Align2::CENTER_CENTER, *sym, FontId::proportional(16.0), col);
        }
    } else if excite >= 0.55 {
        for (dx, sym) in [(-64.0_f32, "!"), (64.0_f32, "*")] {
            let fy = rect.top() + 34.0 + ((time_s * 6.0 + dx as f64).sin() as f32) * 6.0;
            p.text(
                Pos2::new(rect.center().x + dx, fy),
                egui::Align2::CENTER_CENTER,
                sym,
                FontId::proportional(18.0),
                accent,
            );
        }
    } else {
        let fy = rect.top() + 26.0 + ((time_s * 3.0).sin() as f32) * 5.0;
        p.text(
            Pos2::new(rect.right() - 28.0, fy),
            egui::Align2::CENTER_CENTER,
            "~",
            FontId::proportional(18.0),
            accent,
        );
    }
}

fn draw_hd_distance(
    ui: &mut egui::Ui,
    st: &SharedState,
    ui_state: &mut ViewUiState,
    worker: &WorkerHandle,
    time_s: f64,
) {
    ui.horizontal(|ui| {
        ui.heading(RichText::new("RF Proximity Radar & Wi-Fi / BLE Hunter").size(22.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Scan BLE 5").clicked() {
                worker.send(UiCommand::ScanBle);
            }
            if ui.button("Scan Wi-Fi").clicked() {
                worker.send(UiCommand::ScanWifi);
            }
            if !ui_state.dist_target.is_empty() {
                if ui.button("Unlock Target").clicked() {
                    ui_state.dist_kind = DistanceTargetKind::Auto;
                    ui_state.dist_target.clear();
                    worker.send(UiCommand::SetDistanceConfig {
                        kind: DistanceTargetKind::Auto,
                        target: String::new(),
                        env: ui_state.dist_env,
                        tx_power_1m_dbm: ui_state.dist_tx_p1m,
                    });
                }
            }
        });
    });
    ui.add_space(6.0);

    // Quick RF Target Lock Bar (lock onto any specific Wi-Fi AP by BSSID or BLE device by MAC!)
    card_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Hunt Target:");
            if ui
                .selectable_label(ui_state.dist_kind != DistanceTargetKind::Ble, "Wi-Fi AP")
                .clicked()
            {
                if ui_state.dist_kind == DistanceTargetKind::Ble {
                    ui_state.dist_kind = DistanceTargetKind::Wifi;
                    ui_state.dist_target.clear();
                }
            }
            if ui
                .selectable_label(ui_state.dist_kind == DistanceTargetKind::Ble, "BLE 5")
                .clicked()
            {
                if ui_state.dist_kind != DistanceTargetKind::Ble {
                    ui_state.dist_kind = DistanceTargetKind::Ble;
                    ui_state.dist_target.clear();
                }
            }

            if ui_state.dist_kind == DistanceTargetKind::Ble {
                let current_lbl = if !ui_state.dist_target.is_empty() {
                    st.ble_devices
                        .iter()
                        .find(|d| d.addr.eq_ignore_ascii_case(&ui_state.dist_target))
                        .map(|d| {
                            let nm = if !d.name.is_empty() {
                                d.name.as_str()
                            } else if !d.vendor.is_empty() {
                                d.vendor.as_str()
                            } else {
                                "<unnamed>"
                            };
                            format!("{nm} ({}) {} dBm", d.addr, d.rssi)
                        })
                        .unwrap_or_else(|| format!("Locked: {}", ui_state.dist_target))
                } else {
                    "Pick a BLE device (or Scan BLE 5)...".to_string()
                };

                egui::ComboBox::from_id_salt("ble_tracker_combo")
                    .selected_text(current_lbl)
                    .width(340.0)
                    .show_ui(ui, |ui| {
                        if st.ble_devices.is_empty() {
                            ui.weak("No BLE devices scanned yet — click 'Scan BLE 5'");
                        } else {
                            for d in &st.ble_devices {
                                let nm = if !d.name.is_empty() {
                                    d.name.as_str()
                                } else if !d.vendor.is_empty() {
                                    d.vendor.as_str()
                                } else {
                                    "<unnamed>"
                                };
                                let text = format!("{nm}  [{}]  {} dBm", d.addr, d.rssi);
                                let selected = ui_state.dist_target.eq_ignore_ascii_case(&d.addr);
                                if ui.selectable_label(selected, text).clicked() {
                                    ui_state.dist_kind = DistanceTargetKind::Ble;
                                    ui_state.dist_target = d.addr.clone();
                                    worker.send(UiCommand::SetDistanceConfig {
                                        kind: DistanceTargetKind::Ble,
                                        target: d.addr.clone(),
                                        env: ui_state.dist_env,
                                        tx_power_1m_dbm: ui_state.dist_tx_p1m,
                                    });
                                    worker.send(UiCommand::SetView(DisplayView::Distance));
                                }
                            }
                        }
                    });
            } else {
                let current_lbl = if !ui_state.dist_target.is_empty() {
                    st.aps
                        .iter()
                        .find(|a| {
                            a.bssid.eq_ignore_ascii_case(&ui_state.dist_target)
                                || (!a.ssid.is_empty()
                                    && a.ssid.eq_ignore_ascii_case(&ui_state.dist_target))
                        })
                        .map(|a| {
                            let nm = if a.hidden || a.ssid.is_empty() {
                                "<hidden>"
                            } else {
                                a.ssid.as_str()
                            };
                            format!("{nm} [{}] Ch{} {} dBm", a.bssid, a.channel, a.rssi)
                        })
                        .unwrap_or_else(|| format!("Locked: {}", ui_state.dist_target))
                } else {
                    "Pick a Wi-Fi AP to hunt (or Scan Wi-Fi)...".to_string()
                };

                egui::ComboBox::from_id_salt("wifi_tracker_combo")
                    .selected_text(current_lbl)
                    .width(340.0)
                    .show_ui(ui, |ui| {
                        if st.aps.is_empty() {
                            ui.weak("No Wi-Fi APs scanned yet — click 'Scan Wi-Fi'");
                        } else {
                            for a in &st.aps {
                                let nm = if a.hidden || a.ssid.is_empty() {
                                    "<hidden>"
                                } else {
                                    a.ssid.as_str()
                                };
                                let text = format!(
                                    "{nm}  [{}]  Ch{}  {} dBm",
                                    a.bssid, a.channel, a.rssi
                                );
                                let selected = ui_state.dist_target.eq_ignore_ascii_case(&a.bssid);
                                if ui.selectable_label(selected, text).clicked() {
                                    ui_state.dist_kind = DistanceTargetKind::Wifi;
                                    ui_state.dist_target = a.bssid.clone();
                                    worker.send(UiCommand::SetDistanceConfig {
                                        kind: DistanceTargetKind::Wifi,
                                        target: a.bssid.clone(),
                                        env: ui_state.dist_env,
                                        tx_power_1m_dbm: ui_state.dist_tx_p1m,
                                    });
                                    worker.send(UiCommand::SetView(DisplayView::Distance));
                                }
                            }
                        }
                    });
            }

            if !ui_state.dist_target.is_empty() {
                ui.label(
                    RichText::new("● LOCKED")
                        .strong()
                        .color(Color32::from_rgb(74, 222, 128)),
                );
            }
        });
    });
    ui.add_space(8.0);

    let est = st.distance.as_ref();
    let valid = est.map(|e| e.valid).unwrap_or(false);
    let zone = est.map(|e| e.zone.as_str()).unwrap_or("unknown");
    let trend = est.map(|e| e.trend.as_str()).unwrap_or("steady");
    let excite = proximity_excitement(est);
    let hcol = hot_cold_color(excite);
    let species = st
        .status
        .as_ref()
        .map(|s| PetSpecies::from_i32(s.pet_species))
        .unwrap_or(PetSpecies::Kitten);
    let pet_name = if species == PetSpecies::Kitten {
        "Mochi"
    } else {
        "Biscuit"
    };

    let zcol = match zone {
        "immediate" | "near" => Color32::from_rgb(74, 222, 128),
        "mid" => Color32::from_rgb(250, 204, 21),
        "far" => Color32::from_rgb(248, 113, 113),
        _ => Color32::from_rgb(148, 163, 184),
    };

    ui.columns(2, |cols| {
        // Left: Crisp HD animated radar scope (pulses faster & moves target blip inward!)
        card_frame().show(&mut cols[0], |ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(260.0, 220.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, 8.0, Color32::from_rgb(8, 14, 20));
            let c = rect.center();
            let max_r = 92.0;

            let grid_col = Color32::from_rgb(20, 56, 62);
            p.line_segment(
                [Pos2::new(c.x, c.y - max_r - 6.0), Pos2::new(c.x, c.y + max_r + 6.0)],
                Stroke::new(1.0_f32, grid_col),
            );
            p.line_segment(
                [Pos2::new(c.x - max_r - 6.0, c.y), Pos2::new(c.x + max_r + 6.0, c.y)],
                Stroke::new(1.0_f32, grid_col),
            );

            let near_or_closer = matches!(zone, "immediate" | "near");
            let mid_or_closer = near_or_closer || zone == "mid";
            let dim_ring = Color32::from_rgb(28, 66, 70);

            p.circle_stroke(c, max_r, Stroke::new(2.0_f32, if valid { zcol } else { dim_ring }));
            p.circle_stroke(
                c,
                max_r * 0.66,
                Stroke::new(2.0_f32, if mid_or_closer { zcol } else { dim_ring }),
            );
            p.circle_stroke(
                c,
                max_r * 0.33,
                Stroke::new(2.0_f32, if near_or_closer { zcol } else { dim_ring }),
            );

            // Expanding pulse ring accelerates as signal gets hotter!
            let pulse_speed = 0.55 + excite as f64 * 1.65;
            let pulse_frac = (time_s * pulse_speed).fract() as f32;
            let pulse_r = 8.0 + pulse_frac * (max_r - 8.0);
            let pulse_alpha = ((1.0 - pulse_frac) * 210.0) as u8;
            p.circle_stroke(
                c,
                pulse_r,
                Stroke::new(
                    2.0_f32,
                    Color32::from_rgba_unmultiplied(hcol.r(), hcol.g(), hcol.b(), pulse_alpha),
                ),
            );

            // Rotating radar sweep line
            let angle = (time_s * (1.2 + excite as f64 * 2.2)) as f32;
            p.line_segment(
                [c, Pos2::new(c.x + angle.cos() * max_r, c.y + angle.sin() * max_r)],
                Stroke::new(
                    1.6_f32,
                    Color32::from_rgba_unmultiplied(hcol.r(), hcol.g(), hcol.b(), 140),
                ),
            );

            // Live target blip moves closer to bullseye as excitement rises!
            if valid {
                let blip_r = (1.0 - excite) * (max_r * 0.82);
                let blip_ang = (time_s * 0.35) as f32;
                let blip_pos = Pos2::new(
                    c.x + blip_ang.cos() * blip_r,
                    c.y + blip_ang.sin() * blip_r,
                );
                let dot_r = 5.5 + excite * 3.5;
                p.circle_filled(blip_pos, dot_r + 4.0, hcol.linear_multiply(0.28));
                p.circle_filled(blip_pos, dot_r, hcol);
            }
        });

        // Right: Live Excited Pet Companion (Hot-or-Cold Finder!)
        card_frame().show(&mut cols[1], |ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(260.0, 175.0), Sense::hover());
            draw_excited_tracker_pet(ui.painter(), rect, species, excite, valid, hcol, time_s);

            ui.add_space(6.0);
            let cheer = if !valid {
                format!("{pet_name}: Sniffing for target...")
            } else if excite >= 0.82 {
                if species == PetSpecies::Kitten {
                    format!("{pet_name}: PURR!! RIGHT HERE!! FOUND IT!!")
                } else {
                    format!("{pet_name}: WOOF!! RIGHT HERE!! FOUND IT!!")
                }
            } else if excite >= 0.58 {
                if trend == "closer" {
                    format!("{pet_name}: GETTING HOTTER!! KEEP GOING <<")
                } else {
                    format!("{pet_name}: SO WARM! Almost right on top of it!")
                }
            } else if excite >= 0.32 {
                if trend == "closer" {
                    format!("{pet_name}: Warmer! Following the trail <<")
                } else if trend == "farther" {
                    format!("{pet_name}: Wait — getting colder >> turn around!")
                } else {
                    format!("{pet_name}: Caught the scent! Walk around...")
                }
            } else {
                format!("{pet_name}: Faint signal — cold! Keep searching...")
            };
            ui.label(RichText::new(cheer).strong().color(hcol));

            // Continuous COLD -> HOT excitement thermometer bar
            let (bar_rect, _) = ui.allocate_exact_size(
                Vec2::new(ui.available_width().max(180.0), 12.0),
                Sense::hover(),
            );
            let bp = ui.painter();
            bp.rect_filled(bar_rect, 6.0, Color32::from_rgb(20, 28, 40));
            let fill_w = (bar_rect.width() * excite).max(4.0);
            bp.rect_filled(
                Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_rect.height())),
                6.0,
                hcol,
            );
            ui.horizontal(|ui| {
                ui.label(RichText::new("COLD").small().color(Color32::from_rgb(96, 165, 250)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("HOT ({}%)", (excite * 100.0).round() as i32))
                            .small()
                            .strong()
                            .color(hcol),
                    );
                });
            });
        });
    });

    ui.add_space(8.0);
    ui.columns(2, |cols| {
        // Bottom-left: Big distance readout
        card_frame().show(&mut cols[0], |ui| {
            if let Some(e) = est.filter(|e| e.valid) {
                let radio_tag = if e.is_ble { "BLE" } else { "Wi-Fi" };
                ui.label(
                    RichText::new(format!("[{radio_tag}] {}  ({})", e.target_label, e.target_addr))
                        .strong()
                        .color(Color32::from_rgb(56, 189, 248)),
                );
                ui.add_space(4.0);
                let dist_m = e.distance_cm as f32 / 100.0;
                let dist_txt = if dist_m < 10.0 {
                    format!("~{dist_m:.1} m")
                } else {
                    format!("~{dist_m:.0} m")
                };
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(dist_txt)
                            .font(FontId::monospace(40.0))
                            .strong()
                            .color(zcol),
                    );
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new(e.zone.to_uppercase()).strong().color(zcol));
                        let (t_lbl, t_col) = match e.trend.as_str() {
                            "closer" => ("<< CLOSER", Color32::from_rgb(74, 222, 128)),
                            "farther" => (">> FARTHER", Color32::from_rgb(251, 146, 60)),
                            _ => ("== STEADY", Color32::from_rgb(56, 189, 248)),
                        };
                        ui.label(RichText::new(t_lbl).strong().color(t_col));
                    });
                });
                ui.add_space(4.0);
                draw_rssi_bar(ui, e.rssi_raw, ui.available_width().max(180.0));
                ui.add_space(4.0);
                ui.weak(format!(
                    "Band: {:.1}–{:.1} m | RSSI: {} dBm (EMA {:.1}) | n={:.1} ({}) | P1m={} dBm",
                    e.min_distance_cm as f32 / 100.0,
                    e.max_distance_cm as f32 / 100.0,
                    e.rssi_raw,
                    e.rssi_ema_x10 as f32 / 10.0,
                    e.path_loss_n_x10 as f32 / 10.0,
                    e.env,
                    e.tx_power_1m_dbm,
                ));
            } else {
                ui.label("Searching for locked RF target...");
                ui.weak("Tip: BLE devices advertise every 0.1–2s. Keep walking or click 'Scan BLE 5'.");
            }
        });

        // Bottom-right: Path-loss & manual target filter
        card_frame().show(&mut cols[1], |ui| {
            ui.strong("Target & Path-Loss Calibration");
            ui.add_space(6.0);
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label("Radio:");
                for (k, lbl) in [
                    (DistanceTargetKind::Auto, "Auto"),
                    (DistanceTargetKind::Wifi, "Wi-Fi"),
                    (DistanceTargetKind::Ble, "BLE"),
                ] {
                    if ui.selectable_label(ui_state.dist_kind == k, lbl).clicked() {
                        ui_state.dist_kind = k;
                        changed = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Env:");
                for (env, lbl) in [
                    (DistanceEnv::Indoor, "Indoor (2.7)"),
                    (DistanceEnv::Open, "Open (2.0)"),
                    (DistanceEnv::Dense, "Dense (3.5)"),
                ] {
                    if ui.selectable_label(ui_state.dist_env == env, lbl).clicked() {
                        ui_state.dist_env = env;
                        changed = true;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Filter:");
                let r = ui.add(
                    egui::TextEdit::singleline(&mut ui_state.dist_target)
                        .hint_text("SSID, MAC, or BLE name (blank=strongest)")
                        .desired_width(180.0),
                );
                if ui.button("Apply").clicked()
                    || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                {
                    changed = true;
                }
            });
            if changed {
                worker.send(UiCommand::SetDistanceConfig {
                    kind: ui_state.dist_kind,
                    target: ui_state.dist_target.clone(),
                    env: ui_state.dist_env,
                    tx_power_1m_dbm: ui_state.dist_tx_p1m,
                });
            }
        });
    });
}

// ---------------------------------------------------------------------------
// 8. HD BLE 5 Passive Scanner View
// ---------------------------------------------------------------------------

fn draw_hd_ble(
    ui: &mut egui::Ui,
    st: &SharedState,
    ui_state: &mut ViewUiState,
    worker: &WorkerHandle,
) -> Option<DisplayView> {
    let mut jump_to = None;
    ui.horizontal(|ui| {
        ui.heading(
            RichText::new(format!("Passive BLE 5 Observer ({})", st.ble_devices.len())).size(22.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Scan BLE 5").clicked() {
                worker.send(UiCommand::ScanBle);
            }
            ui.add(
                egui::TextEdit::singleline(&mut ui_state.ble_filter)
                    .hint_text("Filter name / vendor / MAC...")
                    .desired_width(180.0),
            );
        });
    });
    ui.add_space(8.0);

    if st.ble_devices.is_empty() {
        card_frame().show(ui, |ui| {
            ui.label("No BLE 5 devices scanned yet in this GUI session — click 'Scan BLE 5'.");
        });
        return None;
    }

    let filter_lc = ui_state.ble_filter.to_lowercase();

    // Permanent multi-target BLE Cell Finder bar (writes /SD:/track_ble.txt)
    card_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("🔵 BLE Cell Finder:")
                    .strong()
                    .color(Color32::from_rgb(192, 132, 252)),
            );
            ui.label(
                RichText::new(format!("{} selected", ui_state.selected_ble_cells.len()))
                    .monospace()
                    .small(),
            );
            ui.separator();
            ui.selectable_value(&mut ui_state.cell_env, DistanceEnv::Open, "Open");
            ui.selectable_value(&mut ui_state.cell_env, DistanceEnv::Indoor, "Indoor");
            ui.selectable_value(&mut ui_state.cell_env, DistanceEnv::Dense, "Dense");
            ui.checkbox(&mut ui_state.cell_autostart, "Auto-start");
            let can_save = !ui_state.selected_ble_cells.is_empty();
            if ui
                .add_enabled(
                    can_save,
                    egui::Button::new(
                        RichText::new("💾 Save to SD (track_ble.txt)")
                            .color(Color32::from_rgb(74, 222, 128)),
                    ),
                )
                .clicked()
            {
                let env_str = match ui_state.cell_env {
                    DistanceEnv::Open => "open",
                    DistanceEnv::Dense => "dense",
                    DistanceEnv::Indoor => "indoor",
                };
                let label = if ui_state.selected_ble_cells.len() > 1 {
                    "BLE Cells"
                } else {
                    "BLE Hunt"
                };
                let mut content = String::from("# T-Dongle S3 Cell Finder (Studio)\n");
                for t in &ui_state.selected_ble_cells {
                    content.push_str(&format!("target={t}\n"));
                }
                content.push_str(&format!("label={label}\nenv={env_str}\n"));
                if ui_state.cell_autostart {
                    content.push_str("autostart=1\n");
                }
                worker.send(UiCommand::SdWriteFile {
                    path: "track_ble.txt".to_string(),
                    content,
                });
            }
            if ui.small_button("Clear SD").clicked() {
                worker.send(UiCommand::SdDeleteFile("track_ble.txt".to_string()));
            }
            if !ui_state.selected_ble_cells.is_empty() && ui.small_button("Uncheck All").clicked() {
                ui_state.selected_ble_cells.clear();
            }
        });
    });
    ui.add_space(6.0);

    card_frame().show(ui, |ui| {
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            egui::Grid::new("ble_table")
                .num_columns(8)
                .striped(true)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    for h in [
                        "Cell",
                        "Name / Vendor",
                        "MAC",
                        "Type",
                        "Signal",
                        "RSSI",
                        "Pkts",
                        "Radar",
                    ] {
                        ui.strong(h);
                    }
                    ui.end_row();

                    for d in &st.ble_devices {
                        let label = if !d.name.is_empty() {
                            d.name.as_str()
                        } else if !d.vendor.is_empty() {
                            d.vendor.as_str()
                        } else {
                            "<unnamed>"
                        };
                        if !filter_lc.is_empty()
                            && !label.to_lowercase().contains(&filter_lc)
                            && !d.vendor.to_lowercase().contains(&filter_lc)
                            && !d.addr.to_lowercase().contains(&filter_lc)
                        {
                            continue;
                        }
                        let cell_key = if !d.name.is_empty() {
                            d.name.clone()
                        } else {
                            d.addr.clone()
                        };
                        let mut sel = ui_state.selected_ble_cells.contains(&cell_key);
                        if ui.checkbox(&mut sel, "").changed() {
                            if sel {
                                ui_state.selected_ble_cells.insert(cell_key);
                            } else {
                                ui_state.selected_ble_cells.remove(&cell_key);
                            }
                        }
                        let is_locked = ui_state.dist_kind == DistanceTargetKind::Ble
                            && ui_state.dist_target.eq_ignore_ascii_case(&d.addr);
                        ui.strong(label);
                        ui.label(RichText::new(&d.addr).monospace().small());
                        ui.label(if d.addr_type == "public" { "Public" } else { "Random" });
                        draw_rssi_bar(ui, d.rssi, 68.0);
                        ui.label(
                            RichText::new(format!("{} dBm", d.rssi))
                                .monospace()
                                .color(rssi_color(d.rssi)),
                        );
                        ui.label(format!("{}", d.packets));
                        let btn_text = if is_locked {
                            RichText::new("Tracking ✓")
                                .strong()
                                .color(Color32::from_rgb(74, 222, 128))
                        } else {
                            RichText::new("Track").color(Color32::from_rgb(56, 189, 248))
                        };
                        if ui.small_button(btn_text).clicked() {
                            let target = d.addr.clone();
                            ui_state.dist_kind = DistanceTargetKind::Ble;
                            ui_state.dist_target = target.clone();
                            worker.send(UiCommand::SetDistanceConfig {
                                kind: DistanceTargetKind::Ble,
                                target,
                                env: ui_state.dist_env,
                                tx_power_1m_dbm: ui_state.dist_tx_p1m,
                            });
                            worker.send(UiCommand::SetView(DisplayView::Distance));
                            jump_to = Some(DisplayView::Distance);
                        }
                        ui.end_row();
                    }
                });
        });
    });
    jump_to
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_ap(ssid: &str, bssid: &str, ch: u32, rssi: i32) -> ApInfo {
        ApInfo {
            ssid: ssid.to_string(),
            bssid: bssid.to_string(),
            channel: ch,
            rssi,
            security: "WPA2-PSK".to_string(),
            mfp: "Optional".to_string(),
            hidden: ssid.is_empty(),
        }
    }

    #[test]
    fn groups_virtual_bssids_across_vendor_patterns() {
        let aps = vec![
            // Pattern 1: sequential last nibble on Ch 6 (4 virtual SSIDs on 1 radio)
            mk_ap("HomeMain", "aa:bb:cc:dd:ee:40", 6, -48),
            mk_ap("HomeIoT", "aa:bb:cc:dd:ee:41", 6, -49),
            mk_ap("HomeGuest", "aa:bb:cc:dd:ee:42", 6, -50),
            mk_ap("", "aa:bb:cc:dd:ee:43", 6, -51),
            // Pattern 2: same trailing 5 octets, first octet local-admin nibble differs (Ch 11)
            mk_ap("MeshA", "10:22:33:44:55:66", 11, -60),
            mk_ap("MeshGuest", "12:22:33:44:55:66", 11, -61),
            mk_ap("MeshBackhaul", "16:22:33:44:55:66", 11, -62),
            // Different channel -> must NOT merge with Ch 6 radio
            mk_ap("OtherCh", "aa:bb:cc:dd:ee:44", 1, -55),
            // Completely unrelated AP on Ch 6
            mk_ap("Neighbor", "de:ad:be:ef:00:01", 6, -75),
        ];

        let groups = group_physical_radios(&aps);
        assert_eq!(groups.len(), 4);
        assert_eq!(groups[0].aps.len(), 4);
        assert_eq!(groups[0].channel, 6);
        assert_eq!(groups[1].aps.len(), 1);
        assert_eq!(groups[1].channel, 1);
        assert_eq!(groups[2].aps.len(), 3);
        assert_eq!(groups[2].channel, 11);
        assert_eq!(groups[3].aps.len(), 1);
    }

    #[test]
    fn maps_wifi_security_and_shell_quoting() {
        assert_eq!(guess_security_k("OPEN"), 0);
        assert_eq!(guess_security_k("WPA2-PSK"), 1);
        assert_eq!(guess_security_k("WPA2-PSK-SHA256"), 2);
        assert_eq!(guess_security_k("WPA3-SAE"), 5);
        assert_eq!(guess_security_k("WPA-PSK"), 9);
        assert_eq!(crate::worker::shell_quote_arg("My WiFi"), "\"My WiFi\"");
        assert_eq!(crate::worker::shell_quote_arg("p@ss\"$1\\"), "\"p@ss\\\"$1\\\\\"");
    }
}
