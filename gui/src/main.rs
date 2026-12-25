mod ctl_rpc;
mod hdlc;
mod proto;
mod rpc_client;
mod sdr_view;
mod tutor_overlay;
mod views;
mod worker;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, FontId, RichText, Stroke, TextureHandle,
    TextureOptions, Vec2,
};

use crate::ctl_rpc::{send_ctl_command, spawn_ctl_server, DEFAULT_CTL_SOCKET};
use crate::proto::*;
use crate::rpc_client::{detect_espressif_port, RpcClient, DEFAULT_BAUD};
use crate::sdr_view::{draw_sdr_view, SdrUiState};
use crate::tutor_overlay::{draw_tutor_overlay, UiRegions};
use crate::views::{draw_hd_view, ViewUiState};
use crate::worker::{DeviceMode, UiCommand, WorkerHandle};

#[derive(Clone, Copy, PartialEq, Eq)]
enum DrawerTab {
    Hidden,
    Shell,
    Logs,
}

struct DongleApp {
    worker: WorkerHandle,
    quit_flag: Arc<Mutex<bool>>,
    start_time: Instant,

    selected_port: String,
    active_view: DisplayView,
    follow_dongle: bool,
    mirror_enabled: bool,

    lcd_texture: Option<TextureHandle>,
    lcd_seq: u64,
    save_note: String,
    shot_counter: u32,

    led_override: bool,
    led_rgb: [u8; 3],
    banner_input: String,
    ota_file_path: String,
    bootrom_armed: bool,

    drawer: DrawerTab,
    shell_input: String,

    view_ui: ViewUiState,
    sdr_ui: SdrUiState,
    ui_regions: UiRegions,
}

impl DongleApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        initial_port: Option<String>,
        ctl_sock: String,
    ) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(13, 17, 23);
        visuals.window_fill = Color32::from_rgb(18, 24, 34);
        visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(22, 29, 41);
        cc.egui_ctx.set_visuals(visuals);

        let selected_port = initial_port
            .clone()
            .or_else(detect_espressif_port)
            .unwrap_or_default();
        let worker = WorkerHandle::spawn(initial_port);
        let quit_flag = Arc::new(Mutex::new(false));
        spawn_ctl_server(ctl_sock, worker.clone(), Arc::clone(&quit_flag));

        Self {
            worker,
            quit_flag,
            start_time: Instant::now(),
            selected_port,
            active_view: DisplayView::Pet,
            follow_dongle: true,
            mirror_enabled: true,
            lcd_texture: None,
            lcd_seq: 0,
            save_note: String::new(),
            shot_counter: 1,
            led_override: false,
            led_rgb: [0, 180, 255],
            banner_input: String::new(),
            ota_file_path: "build/app/zephyr/zephyr.signed.bin".to_string(),
            bootrom_armed: false,
            drawer: DrawerTab::Shell,
            shell_input: String::new(),
            view_ui: ViewUiState::default(),
            sdr_ui: SdrUiState::default(),
            ui_regions: UiRegions::default(),
        }
    }

    fn save_lcd_png(&mut self, w: usize, h: usize, rgba: &[u8]) {
        let scale = 4usize;
        let out_w = (w * scale) as u32;
        let out_h = (h * scale) as u32;
        let mut img = image::RgbaImage::new(out_w, out_h);
        for y in 0..h {
            for x in 0..w {
                let o = (y * w + x) * 4;
                let px = image::Rgba([rgba[o], rgba[o + 1], rgba[o + 2], rgba[o + 3]]);
                for sy in 0..scale {
                    for sx in 0..scale {
                        img.put_pixel((x * scale + sx) as u32, (y * scale + sy) as u32, px);
                    }
                }
            }
        }
        let fname = format!("tdongle_lcd_{}.png", self.shot_counter);
        self.shot_counter += 1;
        match img.save(&fname) {
            Ok(()) => self.save_note = format!("Saved {fname}"),
            Err(e) => self.save_note = format!("Save failed: {e}"),
        }
    }
}

impl eframe::App for DongleApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.quit_flag.lock().map(|q| *q).unwrap_or(false) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        // Keep animated radar, pet bounce, and live telemetry smooth (~20-60 FPS).
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        let time_s = self.start_time.elapsed().as_secs_f64();
        self.ui_regions.begin_frame(ctx.screen_rect());

        // Snapshot shared state from the background RPC worker thread.
        let (
            connected,
            device_mode,
            active_port,
            ports,
            busy_note,
            last_error,
            dongle_view,
            uptime_s,
            ipv4,
            usb_drive_mode,
            storage_snap,
            sd_notice,
            ota_snap,
            ota_progress,
            ota_notice,
            lcd_snapshot,
            sdr_snapshot,
            shell_history,
            logs_snapshot,
        ) = {
            let st = self.worker.state.lock().unwrap();
            let dv = st
                .status
                .as_ref()
                .map(|s| DisplayView::from_i32(s.active_view));
            let up = st.status.as_ref().map(|s| s.uptime_ms / 1000).unwrap_or(0);
            let ip = st
                .status
                .as_ref()
                .map(|s| s.ipv4.clone())
                .unwrap_or_default();
            let usb_mode = st
                .status
                .as_ref()
                .map(|s| s.usb_drive_mode)
                .unwrap_or(false);
            (
                st.connected,
                st.device_mode,
                st.active_port.clone(),
                st.available_ports.clone(),
                st.busy_note.clone(),
                st.last_error.clone(),
                dv,
                up,
                ip,
                usb_mode,
                st.storage.clone(),
                st.sd_notice.clone(),
                st.ota.clone(),
                st.ota_progress,
                st.ota_notice.clone(),
                st.lcd_frame.clone(),
                st.sdr.clone(),
                st.shell_history.clone(),
                st.logs.iter().cloned().collect::<Vec<_>>(),
            )
        };

        let pending_sdr_actions = {
            let mut st = self.worker.state.lock().unwrap();
            std::mem::take(&mut st.pending_sdr_actions)
        };
        for act in pending_sdr_actions {
            sdr_view::apply_sdr_ui_action(&mut self.sdr_ui, &sdr_snapshot, act);
        }

        if self.follow_dongle {
            if let Some(dv) = dongle_view {
                self.active_view = dv;
            }
        }
        if self.selected_port.is_empty() {
            if !active_port.is_empty() {
                self.selected_port = active_port.clone();
            } else if let Some(first) = ports.first() {
                self.selected_port = first.clone();
            }
        }

        // Upload new hardware LCD frame to GPU texture when sequence advances.
        if let Some(ref fb) = lcd_snapshot {
            if fb.seq != self.lcd_seq {
                let img = ColorImage::from_rgba_unmultiplied([fb.width, fb.height], &fb.rgba);
                if let Some(tex) = &mut self.lcd_texture {
                    tex.set(img, TextureOptions::NEAREST);
                } else {
                    self.lcd_texture =
                        Some(ctx.load_texture("hw_lcd", img, TextureOptions::NEAREST));
                }
                self.lcd_seq = fb.seq;
            }
        }

        // -------------------------------------------------------------------
        // Top Panel: Connection bar + View Switcher
        // -------------------------------------------------------------------
        let top_resp = egui::TopBottomPanel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(18, 24, 34))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 49, 66))),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("T-Dongle S3 Studio")
                            .strong()
                            .size(16.0)
                            .color(Color32::from_rgb(56, 189, 248)),
                    );
                    ui.separator();

                    let (dot_col, status_txt) = if connected && device_mode == DeviceMode::Sdr {
                        (
                            Color32::from_rgb(192, 132, 252),
                            format!("SDR Spectrum Mode ({active_port})"),
                        )
                    } else if connected && usb_drive_mode {
                        (
                            Color32::from_rgb(56, 189, 248),
                            format!("USB Drive Mode ({active_port})"),
                        )
                    } else if connected {
                        (
                            Color32::from_rgb(74, 222, 128),
                            format!("RF Lab Mode ({active_port})"),
                        )
                    } else {
                        (Color32::from_rgb(248, 113, 113), "Disconnected".to_string())
                    };
                    ui.label(RichText::new("●").color(dot_col));
                    ui.label(RichText::new(status_txt).strong());

                    egui::ComboBox::from_id_salt("port_combo")
                        .selected_text(if self.selected_port.is_empty() {
                            "Auto-detect"
                        } else {
                            &self.selected_port
                        })
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.selected_port,
                                String::new(),
                                "Auto-detect",
                            );
                            for p in &ports {
                                ui.selectable_value(&mut self.selected_port, p.clone(), p);
                            }
                        });

                    if ui.button("↻").on_hover_text("Refresh serial ports").clicked() {
                        self.worker.send(UiCommand::RefreshPorts);
                    }
                    if connected {
                        if ui.button("Disconnect").clicked() {
                            self.worker.send(UiCommand::Disconnect);
                        }
                    } else if ui.button("Connect").clicked() {
                        let p = if self.selected_port.is_empty() {
                            None
                        } else {
                            Some(self.selected_port.clone())
                        };
                        self.worker.send(UiCommand::Connect(p));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if connected {
                            let clock = format!(
                                "{:02}:{:02}:{:02}",
                                uptime_s / 3600,
                                (uptime_s / 60) % 60,
                                uptime_s % 60
                            );
                            ui.label(RichText::new(clock).monospace().weak());
                            if !ipv4.is_empty() {
                                ui.separator();
                                ui.label(
                                    RichText::new(&ipv4)
                                        .monospace()
                                        .color(Color32::from_rgb(74, 222, 128)),
                                );
                            }
                        }
                        if !busy_note.is_empty() {
                            ui.separator();
                            ui.spinner();
                            ui.label(
                                RichText::new(&busy_note).color(Color32::from_rgb(250, 204, 21)),
                            );
                        }
                    });
                });

                if !(connected && device_mode == DeviceMode::Sdr) {
                    ui.add_space(6.0);
                    let tabs_resp = ui.horizontal_wrapped(|ui| {
                        for v in DisplayView::ALL_ORDERED {
                            let selected = self.active_view == v;
                            if ui.selectable_label(selected, v.label()).clicked() {
                                self.active_view = v;
                                self.worker.send(UiCommand::SetView(v));
                            }
                        }
                        ui.separator();
                        ui.checkbox(&mut self.follow_dongle, "Follow BOOT button")
                            .on_hover_text(
                                "Automatically switch the HD view when you press BOOT on the dongle",
                            );
                    });
                    self.ui_regions.register("view_tabs", tabs_resp.response.rect);
                }

                if let Some(err) = &last_error {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("Warning: {err}"))
                            .small()
                            .color(Color32::from_rgb(248, 113, 113)),
                    );
                }
            });
        self.ui_regions.register("top_bar", top_resp.response.rect);

        // -------------------------------------------------------------------
        // Left Sidebar: Live Hardware LCD Mirror + Dongle Controls
        // -------------------------------------------------------------------
        let side_resp = egui::SidePanel::left("controls_sidebar")
            .exact_width(356.0)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(16, 21, 30))
                    .inner_margin(egui::Margin::same(12))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 49, 66))),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if connected && device_mode == DeviceMode::Sdr {
                        let w = self.worker.clone();
                        sdr_view::draw_sdr_sidebar(ui, &sdr_snapshot, &mut self.sdr_ui, &|cmd| {
                            w.send(cmd);
                        });
                        return;
                    }
                    // 1. Live Hardware 160x80 LCD Mirror (2x crisp bezel)
                    ui.horizontal(|ui| {
                        ui.strong("Live Hardware LCD (160×80)");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .checkbox(&mut self.mirror_enabled, "Live")
                                .changed()
                            {
                                self.worker
                                    .send(UiCommand::SetMirrorEnabled(self.mirror_enabled));
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let lcd_resp = egui::Frame::new()
                        .fill(Color32::from_rgb(6, 9, 14))
                        .stroke(Stroke::new(2.0_f32, Color32::from_rgb(51, 65, 85)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            if let Some(tex) = &self.lcd_texture {
                                ui.image((tex.id(), Vec2::new(320.0, 160.0)));
                            } else {
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::new(320.0, 160.0), egui::Sense::hover());
                                ui.painter().text(
                                    r.center(),
                                    egui::Align2::CENTER_CENTER,
                                    if connected {
                                        "Capturing LCD..."
                                    } else {
                                        "Not connected"
                                    },
                                    FontId::proportional(14.0),
                                    Color32::from_rgb(100, 116, 139),
                                );
                            }
                        });
                    self.ui_regions.register("lcd_mirror", lcd_resp.response.rect);
                    ui.horizontal(|ui| {
                        if let Some(ref fb) = lcd_snapshot {
                            ui.weak(format!("{} ms/frame", fb.capture_ms));
                            if ui.small_button("Save 4× PNG").clicked() {
                                self.save_lcd_png(fb.width, fb.height, &fb.rgba);
                            }
                        }
                        if !self.save_note.is_empty() {
                            ui.label(
                                RichText::new(&self.save_note)
                                    .small()
                                    .color(Color32::from_rgb(74, 222, 128)),
                            );
                        }
                    });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 2. Quick RF Scans
                    ui.strong("Read-Only RF Interrogators");
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Scan Wi-Fi").clicked() {
                            self.worker.send(UiCommand::ScanWifi);
                        }
                        if ui.button("Scan BLE 5").clicked() {
                            self.worker.send(UiCommand::ScanBle);
                        }
                        if ui.button("Scan LAN").clicked() {
                            self.worker.send(UiCommand::ScanLan);
                        }
                    });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 3. APA102 RGB LED Control
                    ui.strong("APA102 RGB LED");
                    ui.add_space(4.0);
                    let mut led_changed = false;
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(!self.led_override, "Auto (Pet Mood)")
                            .clicked()
                        {
                            self.led_override = false;
                            led_changed = true;
                        }
                        if ui.selectable_label(self.led_override, "Manual RGB").clicked() {
                            self.led_override = true;
                            led_changed = true;
                        }
                    });
                    if self.led_override {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Color:");
                            if ui.color_edit_button_srgb(&mut self.led_rgb).changed() {
                                led_changed = true;
                            }
                            ui.monospace(format!(
                                "#{:02X}{:02X}{:02X}",
                                self.led_rgb[0], self.led_rgb[1], self.led_rgb[2]
                            ));
                        });
                    }
                    if led_changed {
                        self.worker.send(UiCommand::SetLed {
                            override_enabled: self.led_override,
                            r: self.led_rgb[0],
                            g: self.led_rgb[1],
                            b: self.led_rgb[2],
                        });
                    }

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 4. Custom Overview Banner Message
                    ui.strong("Overview LCD Banner");
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.banner_input)
                                .hint_text("Custom message...")
                                .desired_width(200.0),
                        );
                        if ui.button("Set").clicked()
                            || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            self.worker
                                .send(UiCommand::DisplayMessage(self.banner_input.clone()));
                        }
                        if ui.button("Clear").clicked() {
                            self.banner_input.clear();
                            self.worker.send(UiCommand::DisplayMessage(String::new()));
                        }
                    });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 5. microSD Card & Switchable USB Flash Drive Mode
                    ui.strong("microSD & USB Flash Drive");
                    ui.add_space(4.0);
                    if usb_drive_mode {
                        ui.label(
                            RichText::new("● USB Flash Drive Active (host owns SD)")
                                .small()
                                .color(Color32::from_rgb(56, 189, 248)),
                        );
                        ui.add_space(4.0);
                        if ui
                            .button(
                                RichText::new("⏏ Exit USB Drive → RF Lab")
                                    .strong()
                                    .color(Color32::from_rgb(74, 222, 128)),
                            )
                            .on_hover_text(
                                "Safely eject the drive in your OS first, then click to reboot back into RF Lab mode",
                            )
                            .clicked()
                        {
                            self.worker.send(UiCommand::ExitUsbDriveMode);
                        }
                    } else {
                        if let Some(ref sd) = storage_snap {
                            if sd.mounted {
                                ui.label(
                                    RichText::new(format!(
                                        "SD Mounted: {} / {} MB free{}",
                                        sd.free_mb,
                                        sd.total_mb,
                                        if sd.logging_enabled {
                                            format!("  •  REC ({} rows)", sd.log_entries)
                                        } else {
                                            String::new()
                                        }
                                    ))
                                    .small()
                                    .color(if sd.logging_enabled {
                                        Color32::from_rgb(250, 204, 21)
                                    } else {
                                        Color32::from_rgb(74, 222, 128)
                                    }),
                                );
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    let log_lbl = if sd.logging_enabled {
                                        "Stop CSV Log"
                                    } else {
                                        "Start CSV Log"
                                    };
                                    if ui.button(log_lbl).clicked() {
                                        self.worker.send(UiCommand::SdSetLogging {
                                            enabled: !sd.logging_enabled,
                                            interval_s: 0,
                                        });
                                    }
                                    if ui.button("Log Now").clicked() {
                                        self.worker.send(UiCommand::SdLogSnapshotNow);
                                    }
                                    if ui.button("BMP → SD").clicked() {
                                        self.worker.send(UiCommand::SdSaveScreenshot);
                                    }
                                    if ui.button("Save Cfg").clicked() {
                                        self.worker.send(UiCommand::SdSaveConfig);
                                    }
                                });
                            } else {
                                ui.label(
                                    RichText::new("No microSD card mounted")
                                        .small()
                                        .weak(),
                                );
                            }
                        }
                        ui.add_space(4.0);
                        let modes_resp = ui.add_enabled_ui(connected && device_mode == DeviceMode::RfLab, |ui| {
                            if ui
                                .button(
                                    RichText::new("📡 Switch to SDR Spectrum Mode")
                                        .color(Color32::from_rgb(192, 132, 252))
                                        .strong(),
                                )
                                .on_hover_text(
                                    "Swaps MCUboot into /SD:/apps/sdr.bin (2.4 GHz hardware RF spectrum analyzer) and reconnects in SDR Mode",
                                )
                                .clicked()
                            {
                                self.worker.send(UiCommand::EnterSdrMode);
                            }
                            ui.add_space(2.0);
                            if ui
                                .button(
                                    RichText::new("💾 Switch to USB Flash Drive Mode")
                                        .color(Color32::from_rgb(56, 189, 248))
                                        .strong(),
                                )
                                .on_hover_text(
                                    "Unmounts /SD: and reboots into Composite USB Mass Storage + CDC-ACM RPC mode",
                                )
                                .clicked()
                            {
                                self.worker.send(UiCommand::EnterUsbDriveMode);
                            }
                        });
                        self.ui_regions.register("mode_buttons", modes_resp.response.rect);
                    }
                    if let Some(ref note) = sd_notice {
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(note)
                                .small()
                                .color(Color32::from_rgb(148, 163, 184)),
                        );
                    }

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 6. MCUboot A/B Firmware Update (microSD + Pigweed RPC)
                    ui.strong("Firmware Update (MCUboot)");
                    ui.add_space(4.0);
                    if let Some(ref ota) = ota_snap {
                        let badge = if ota.mcuboot_enabled {
                            if ota.confirmed {
                                format!("{} • Confirmed ✓", ota.fw_version)
                            } else {
                                format!("{} • Testing (unconfirmed)", ota.fw_version)
                            }
                        } else {
                            "MCUboot not active".to_string()
                        };
                        ui.label(
                            RichText::new(badge)
                                .small()
                                .color(if ota.mcuboot_enabled && ota.confirmed {
                                    Color32::from_rgb(74, 222, 128)
                                } else {
                                    Color32::from_rgb(250, 204, 21)
                                }),
                        );
                    }
                    if let Some((done, total)) = ota_progress {
                        let frac = if total > 0 {
                            (done as f32 / total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .text(format!("{} / {} KB", done / 1024, total / 1024))
                                .animate(true),
                        );
                    }
                    ui.add_enabled_ui(connected && !usb_drive_mode && ota_progress.is_none(), |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.ota_file_path)
                                    .hint_text("zephyr.signed.bin")
                                    .desired_width(195.0),
                            );
                            if ui
                                .button("Flash via RPC")
                                .on_hover_text(
                                    "Stream signed MCUboot .bin into slot1 over Pigweed RPC and reboot to swap",
                                )
                                .clicked()
                            {
                                self.worker
                                    .send(UiCommand::OtaStreamFile(self.ota_file_path.clone()));
                            }
                        });
                        if ui
                            .button("Flash /SD:/update.bin")
                            .on_hover_text(
                                "Copy /SD:/update.bin from microSD into MCUboot slot1 and reboot to swap",
                            )
                            .clicked()
                        {
                            self.worker
                                .send(UiCommand::ApplySdUpdate("update.bin".to_string()));
                        }
                    });
                    if let Some(ref note) = ota_notice {
                        ui.label(
                            RichText::new(note)
                                .small()
                                .color(Color32::from_rgb(148, 163, 184)),
                        );
                    }

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 7. Bootloader (2-step arm to prevent accidental click)
                    ui.strong("Device Control");
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if !self.bootrom_armed {
                            if ui.button("Enter ROM Bootloader...").clicked() {
                                self.bootrom_armed = true;
                            }
                        } else {
                            if ui
                                .button(
                                    RichText::new("Confirm Reboot to ROM")
                                        .color(Color32::from_rgb(248, 113, 113))
                                        .strong(),
                                )
                                .clicked()
                            {
                                self.bootrom_armed = false;
                                self.worker.send(UiCommand::RebootToBootloader);
                            }
                            if ui.button("Cancel").clicked() {
                                self.bootrom_armed = false;
                            }
                        }
                    });
                });
            });
        self.ui_regions.register("sidebar", side_resp.response.rect);

        // -------------------------------------------------------------------
        // Bottom Panel: Zephyr Shell & Live HDLC Device Logs Drawer
        // -------------------------------------------------------------------
        let drawer_resp = egui::TopBottomPanel::bottom("bottom_drawer")
            .resizable(true)
            .default_height(170.0)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(15, 20, 29))
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 49, 66))),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(self.drawer == DrawerTab::Shell, "Zephyr Shell (RPC)")
                        .clicked()
                    {
                        self.drawer = if self.drawer == DrawerTab::Shell {
                            DrawerTab::Hidden
                        } else {
                            DrawerTab::Shell
                        };
                    }
                    if ui
                        .selectable_label(
                            self.drawer == DrawerTab::Logs,
                            format!("Device Logs ({})", logs_snapshot.len()),
                        )
                        .clicked()
                    {
                        self.drawer = if self.drawer == DrawerTab::Logs {
                            DrawerTab::Hidden
                        } else {
                            DrawerTab::Logs
                        };
                    }
                    if self.drawer == DrawerTab::Logs {
                        if ui.small_button("Clear").clicked() {
                            if let Ok(mut st) = self.worker.state.lock() {
                                st.logs.clear();
                            }
                        }
                    }
                });

                match self.drawer {
                    DrawerTab::Hidden => {}
                    DrawerTab::Shell => {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.monospace("uart:~$");
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.shell_input)
                                    .font(FontId::monospace(13.0))
                                    .hint_text("wifi status | net iface | wifi connect -s SSID -p PASS -k 1")
                                    .desired_width(ui.available_width() - 70.0),
                            );
                            if ui.button("Run").clicked()
                                || (resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                            {
                                let cmd = self.shell_input.trim().to_string();
                                if !cmd.is_empty() {
                                    self.worker.send(UiCommand::ExecShell(cmd));
                                    self.shell_input.clear();
                                }
                            }
                        });
                        egui::ScrollArea::vertical()
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                for line in &shell_history {
                                    ui.monospace(line);
                                }
                            });
                    }
                    DrawerTab::Logs => {
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                for line in &logs_snapshot {
                                    ui.label(
                                        RichText::new(line)
                                            .monospace()
                                            .size(11.5)
                                            .color(Color32::from_rgb(186, 200, 218)),
                                    );
                                }
                            });
                    }
                }
            });

        // -------------------------------------------------------------------
        // Central Panel: High-Res Native HD Version of the Active Screen
        // -------------------------------------------------------------------
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(13, 17, 23))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if usb_drive_mode {
                        egui::Frame::new()
                            .fill(Color32::from_rgb(18, 34, 52))
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin::same(20))
                            .stroke(Stroke::new(1.5_f32, Color32::from_rgb(56, 189, 248)))
                            .show(ui, |ui| {
                                ui.heading(
                                    RichText::new("USB Flash Drive Mode Active")
                                        .color(Color32::from_rgb(56, 189, 248))
                                        .strong(),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    "The 8 GB microSD card is currently exposed to your computer as a standard USB Mass Storage flash drive (LilyGO T-Dongle S3).",
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "Browse /logs/*.csv, /shots/*.bmp, and config.ini in your file manager. When finished, safely eject the drive in your OS, then click 'Exit USB Drive → RF Lab' (or press BOOT on the dongle).",
                                    )
                                    .weak(),
                                );
                                ui.add_space(12.0);
                                if ui
                                    .button(
                                        RichText::new("⏏ Exit USB Drive → RF Lab")
                                            .size(15.0)
                                            .strong()
                                            .color(Color32::from_rgb(74, 222, 128)),
                                    )
                                    .clicked()
                                {
                                    self.worker.send(UiCommand::ExitUsbDriveMode);
                                }
                            });
                        return;
                    }
                    if connected && device_mode == DeviceMode::Sdr {
                        draw_sdr_view(
                            ui,
                            &sdr_snapshot,
                            &mut self.sdr_ui,
                            &mut self.ui_regions,
                            &|cmd| {
                                self.worker.send(cmd);
                            },
                        );
                        return;
                    }
                    let jump = {
                        let st = self.worker.state.lock().unwrap();
                        draw_hd_view(
                            ui,
                            ctx,
                            self.active_view,
                            &st,
                            &mut self.view_ui,
                            &self.worker,
                            time_s,
                        )
                    };
                    if let Some(next_view) = jump {
                        self.active_view = next_view;
                    }
                });
            });
        self.ui_regions.register("drawer", drawer_resp.response.rect);
        self.ui_regions.register("canvas", ctx.available_rect());

        // Publish available region names & render agent-led spotlight + tutor card on top.
        let tutor_snap = {
            let mut st = self.worker.state.lock().unwrap();
            let mut names: Vec<String> = self
                .ui_regions
                .named
                .keys()
                .map(|k| (*k).to_string())
                .collect();
            names.sort();
            st.ui_region_names = names;
            st.tutor.clone()
        };
        let (acked, dismissed) = draw_tutor_overlay(ctx, &self.ui_regions, &tutor_snap, time_s);
        if acked || dismissed {
            if let Ok(mut st) = self.worker.state.lock() {
                if dismissed {
                    st.tutor.card = None;
                    st.tutor.highlight = None;
                } else if acked {
                    if let Some(ref mut c) = st.tutor.card {
                        c.acked = true;
                    }
                }
            }
        }
    }
}

/// Headless CLI smoke-test mode (`--probe`) to verify native Rust HDLC + Pigweed RPC
/// against live hardware without opening a window.
fn run_probe(port_opt: Option<String>) -> Result<(), String> {
    let port = port_opt
        .or_else(detect_espressif_port)
        .ok_or_else(|| "No Espressif USB-Serial/JTAG port found".to_string())?;
    println!("Probing T-Dongle S3 on {port} via native Rust Pigweed HDLC RPC...");
    let mut client = RpcClient::open(&port, DEFAULT_BAUD)?;

    let st = client.get_status()?;
    println!(
        "  GetStatus:       uptime={}ms view={:?} pet={:?}({}) ip={:?}",
        st.uptime_ms,
        DisplayView::from_i32(st.active_view),
        PetSpecies::from_i32(st.pet_species),
        st.pet_mood,
        st.ipv4
    );

    let rep = client.get_channel_report()?;
    println!(
        "  ChannelReport:   total_aps={} best_ch={} channels={}",
        rep.total_aps,
        rep.best_channel,
        rep.channels.len()
    );

    let dist = client.get_distance_estimate()?;
    println!(
        "  Distance:        valid={} target={:?} ~{:.1}m ({}, {}) rssi={}dBm",
        dist.valid,
        dist.target_label,
        dist.distance_cm as f32 / 100.0,
        dist.zone,
        dist.trend,
        dist.rssi_raw
    );

    let (w, h, rgba) = client.capture_screen_rgba()?;
    println!("  CaptureScreen:   {}x{} ({} RGBA bytes)", w, h, rgba.len());

    let sh = client.exec_shell("wifi status")?;
    println!(
        "  ExecShell:       exit={} first_line={:?}",
        sh.exit_code,
        sh.output.lines().next().unwrap_or("")
    );

    println!("All native Rust Pigweed RPC probes succeeded!");
    Ok(())
}

fn main() -> eframe::Result<()> {
    let mut port: Option<String> = None;
    let mut probe = false;
    let mut headless = false;
    let mut ctl_sock = DEFAULT_CTL_SOCKET.to_string();
    let mut ctl_cmd: Option<Vec<String>> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--probe" => probe = true,
            "--headless" => headless = true,
            "--ctl-sock" => {
                if let Some(s) = args.next() {
                    ctl_sock = s;
                }
            }
            "--ctl" => {
                ctl_cmd = Some(args.collect());
                break;
            }
            "-p" | "--port" => port = args.next(),
            "-h" | "--help" => {
                println!(
                    "Usage: tdongle-gui [--port /dev/ttyACM*] [--probe] [--headless] [--ctl-sock PATH] [--ctl <cmd> ...]"
                );
                return Ok(());
            }
            _ => {}
        }
    }

    if let Some(parts) = ctl_cmd {
        let line = if parts.is_empty() {
            "help".to_string()
        } else {
            parts.join(" ")
        };
        match send_ctl_command(&ctl_sock, &line) {
            Ok(resp) => {
                println!("{resp}");
                return Ok(());
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }

    if probe {
        if let Err(e) = run_probe(port) {
            eprintln!("Probe failed: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }

    if headless {
        let worker = WorkerHandle::spawn(port);
        let quit_flag = Arc::new(Mutex::new(false));
        spawn_ctl_server(ctl_sock.clone(), worker, Arc::clone(&quit_flag));
        println!("T-Dongle S3 Studio headless daemon listening on {ctl_sock}");
        while !quit_flag.lock().map(|q| *q).unwrap_or(true) {
            std::thread::sleep(Duration::from_millis(50));
        }
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("T-Dongle S3 Studio — HD RF Dashboard & Controller")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([900.0, 600.0]),
        ..Default::default()
    };

    eframe::run_native(
        "T-Dongle S3 Studio",
        options,
        Box::new(move |cc| Ok(Box::new(DongleApp::new(cc, port, ctl_sock)))),
    )
}
