//! Background serial + Pigweed RPC worker thread keeping the egui UI at 60 FPS.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::proto::*;
use crate::rpc_client::{detect_espressif_port, list_candidate_ports, RpcClient, DEFAULT_BAUD};
use crate::sdr_view::{SdrState, SdrUiAction, MAX_SDR_WF_ROWS};
use crate::tutor_overlay::TutorOverlayState;

pub const MAX_WATERFALL_ROWS: usize = 120;
pub const MAX_RSSI_HISTORY: usize = 120;
pub const MAX_LOG_LINES: usize = 400;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum DeviceMode {
    #[default]
    RfLab,
    Sdr,
}

#[derive(Clone)]
pub struct FrameBuffer {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub seq: u64,
    pub capture_ms: u32,
}

#[derive(Default)]
pub struct SharedState {
    pub connected: bool,
    pub device_mode: DeviceMode,
    pub active_port: String,
    pub available_ports: Vec<String>,
    pub busy_note: String,
    pub last_error: Option<String>,
    pub sdr: SdrState,

    pub status: Option<StatusResponse>,
    pub storage: Option<StorageInfo>,
    pub ota: Option<OtaInfo>,
    pub ota_progress: Option<(u32, u32)>,
    pub ota_notice: Option<String>,
    pub sd_notice: Option<String>,
    pub wifi_notice: Option<String>,
    pub channels: Option<ChannelReport>,
    pub link: Option<LinkQuality>,
    pub distance: Option<DistanceEstimate>,
    pub aps: Vec<ApInfo>,
    pub ble_devices: Vec<BleDevice>,
    pub lan_hosts: Vec<LanHost>,

    /// Newest sweep at front (index 0), each row has 13 channel overlap energies.
    pub waterfall: VecDeque<[u32; 13]>,
    /// Chronological RSSI history (oldest first, newest at back).
    pub rssi_history: VecDeque<i32>,

    pub lcd_frame: Option<FrameBuffer>,
    pub shell_history: Vec<String>,
    pub logs: VecDeque<String>,
    /// Internal Studio worker/mode-switch trace events (for CLI/agent debugging).
    pub studio_events: VecDeque<String>,
    /// Agent-led spotlight highlight box and interactive Tutor / Guided Lab card.
    pub tutor: TutorOverlayState,
    /// Snapshot of currently visible named UI regions for `--ctl regions`.
    pub ui_region_names: Vec<String>,
    /// Queued SDR++ UI actions from `--ctl` (drained on the egui thread).
    pub pending_sdr_actions: Vec<SdrUiAction>,
}

pub enum UiCommand {
    Connect(Option<String>),
    Disconnect,
    RefreshPorts,
    SetMirrorEnabled(bool),
    SetView(DisplayView),
    SetPet {
        species: PetSpecies,
        boop: bool,
    },
    SetLed {
        override_enabled: bool,
        r: u8,
        g: u8,
        b: u8,
    },
    DisplayMessage(String),
    ScanWifi,
    ScanBle,
    ScanLan,
    SetDistanceConfig {
        kind: DistanceTargetKind,
        target: String,
        env: DistanceEnv,
        tx_power_1m_dbm: i32,
    },
    ExecShell(String),
    ConnectWifi {
        ssid: String,
        password: String,
        security_k: u8,
    },
    DisconnectWifi,
    SdSetLogging {
        enabled: bool,
        interval_s: u32,
    },
    SdLogSnapshotNow,
    SdSaveScreenshot,
    SdSaveConfig,
    SdWriteFile {
        path: String,
        content: String,
    },
    SdDeleteFile(String),
    EnterUsbDriveMode,
    ExitUsbDriveMode,
    EnterSdrMode,
    ExitSdrMode,
    SdrAdjustGain(i8),
    SdrCycleLcdMode,
    SdrResetPeaks,
    SdrSetPaused(bool),
    SdrTune { start_khz: u32, step_khz: u32 },
    SdrSetRbw(u8),
    ApplySdUpdate(String),
    OtaStreamFile(String),
    RebootToBootloader,
}

#[derive(Clone)]
pub struct WorkerHandle {
    pub state: Arc<Mutex<SharedState>>,
    tx: Sender<UiCommand>,
}

impl WorkerHandle {
    #[cfg(test)]
    pub fn from_sender_for_test(state: Arc<Mutex<SharedState>>, tx: Sender<UiCommand>) -> Self {
        Self { state, tx }
    }

    pub fn spawn(initial_port: Option<String>) -> Self {
        let state = Arc::new(Mutex::new(SharedState {
            available_ports: list_candidate_ports(),
            ..Default::default()
        }));
        let (tx, rx) = mpsc::channel::<UiCommand>();
        let state_bg = Arc::clone(&state);
        thread::spawn(move || worker_loop(state_bg, rx, initial_port));
        Self { state, tx }
    }

    pub fn send(&self, cmd: UiCommand) {
        let _ = self.tx.send(cmd);
    }
}

fn push_logs(state: &Arc<Mutex<SharedState>>, lines: &mut Vec<String>) {
    if lines.is_empty() {
        return;
    }
    if let Ok(mut st) = state.lock() {
        for line in lines.drain(..) {
            st.logs.push_back(line);
            while st.logs.len() > MAX_LOG_LINES {
                st.logs.pop_front();
            }
        }
    }
}

fn set_busy(state: &Arc<Mutex<SharedState>>, msg: &str) {
    if let Ok(mut st) = state.lock() {
        st.busy_note = msg.to_string();
    }
}

fn set_error(state: &Arc<Mutex<SharedState>>, err: Option<String>) {
    if let Ok(mut st) = state.lock() {
        if let Some(ref msg) = err {
            push_studio_event_locked(&mut st, &format!("ERR: {msg}"));
        }
        st.last_error = err;
    }
}

fn push_studio_event_locked(st: &mut SharedState, msg: &str) {
    st.studio_events.push_back(msg.to_string());
    while st.studio_events.len() > MAX_LOG_LINES {
        st.studio_events.pop_front();
    }
}

fn log_event(state: &Arc<Mutex<SharedState>>, msg: &str) {
    if let Ok(mut st) = state.lock() {
        push_studio_event_locked(&mut st, msg);
    }
}

fn record_channel_report(st: &mut SharedState, rep: ChannelReport) {
    if rep.channels.len() == 13 {
        let mut row = [0u32; 13];
        for (i, ch) in rep.channels.iter().enumerate() {
            row[i] = ch.overlap_score;
        }
        st.waterfall.push_front(row);
        while st.waterfall.len() > MAX_WATERFALL_ROWS {
            st.waterfall.pop_back();
        }
    }
    st.channels = Some(rep);
}

fn worker_loop(
    state: Arc<Mutex<SharedState>>,
    rx: Receiver<UiCommand>,
    initial_port: Option<String>,
) {
    let mut client: Option<RpcClient> = None;
    let mut sdr_session: Option<SdrSession> = None;
    let mut mirror_enabled = true;
    let mut log_buf = Vec::new();
    let mut frame_seq: u64 = 0;

    let mut last_status_poll = Instant::now() - Duration::from_secs(10);
    let mut last_telemetry_poll = Instant::now() - Duration::from_secs(10);
    let mut last_channel_poll = Instant::now() - Duration::from_secs(10);
    let mut last_storage_poll = Instant::now() - Duration::from_secs(10);
    let mut last_lcd_poll = Instant::now() - Duration::from_secs(10);
    let mut auto_reconnect_until: Option<Instant> = None;
    let mut last_reconnect_try = Instant::now() - Duration::from_secs(10);

    // Try auto-connecting at startup (auto-detects RF Lab vs SDR Mode).
    let start_port = initial_port.or_else(detect_espressif_port);
    if let Some(p) = start_port {
        connect_any(&state, &mut client, &mut sdr_session, &p);
    }

    loop {
        // Process all queued UI commands immediately.
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                UiCommand::Connect(port_opt) => {
                    let target = port_opt.or_else(detect_espressif_port);
                    if let Some(p) = target {
                        connect_any(&state, &mut client, &mut sdr_session, &p);
                        last_status_poll = Instant::now() - Duration::from_secs(10);
                        last_telemetry_poll = Instant::now() - Duration::from_secs(10);
                        last_channel_poll = Instant::now() - Duration::from_secs(10);
                    } else {
                        set_error(
                            &state,
                            Some("No T-Dongle S3 USB-JTAG port found".to_string()),
                        );
                    }
                }
                UiCommand::Disconnect => {
                    if let Some(mut s) = sdr_session.take() {
                        let _ = s.port.write_all(b"q");
                    }
                    client = None;
                    if let Ok(mut st) = state.lock() {
                        st.connected = false;
                        st.busy_note.clear();
                    }
                }
                UiCommand::RefreshPorts => {
                    let ports = list_candidate_ports();
                    if let Ok(mut st) = state.lock() {
                        st.available_ports = ports;
                    }
                }
                UiCommand::SetMirrorEnabled(enabled) => {
                    mirror_enabled = enabled;
                }
                UiCommand::SetView(view) => {
                    if let Some(c) = client.as_mut() {
                        match c.set_view(view) {
                            Ok(()) => {
                                set_error(&state, None);
                                last_status_poll = Instant::now() - Duration::from_secs(10);
                                last_lcd_poll = Instant::now() - Duration::from_secs(10);
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::SetPet { species, boop } => {
                    if let Some(c) = client.as_mut() {
                        match c.set_pet(species, boop) {
                            Ok(()) => {
                                set_error(&state, None);
                                last_status_poll = Instant::now() - Duration::from_secs(10);
                                last_lcd_poll = Instant::now() - Duration::from_secs(10);
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::SetLed {
                    override_enabled,
                    r,
                    g,
                    b,
                } => {
                    if let Some(c) = client.as_mut() {
                        match c.set_led(override_enabled, r, g, b) {
                            Ok(()) => {
                                set_error(&state, None);
                                last_status_poll = Instant::now() - Duration::from_secs(10);
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::DisplayMessage(text) => {
                    if let Some(c) = client.as_mut() {
                        match c.display_message(&text) {
                            Ok(()) => {
                                set_error(&state, None);
                                last_status_poll = Instant::now() - Duration::from_secs(10);
                                last_lcd_poll = Instant::now() - Duration::from_secs(10);
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::ScanWifi => {
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, "Scanning 2.4 GHz Wi-Fi...");
                        match c.scan_wifi() {
                            Ok(aps) => {
                                let rep = c.get_channel_report().ok();
                                if let Ok(mut st) = state.lock() {
                                    st.aps = aps;
                                    if let Some(r) = rep {
                                        record_channel_report(&mut st, r);
                                    }
                                    st.last_error = None;
                                }
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                        set_busy(&state, "");
                    }
                }
                UiCommand::ScanBle => {
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, "Scanning passive BLE 5...");
                        match c.scan_ble() {
                            Ok(devs) => {
                                if let Ok(mut st) = state.lock() {
                                    st.ble_devices = devs;
                                    st.last_error = None;
                                }
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                        set_busy(&state, "");
                    }
                }
                UiCommand::ScanLan => {
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, "Sweeping /24 LAN (ICMP + ARP)...");
                        match c.scan_lan() {
                            Ok(hosts) => {
                                if let Ok(mut st) = state.lock() {
                                    st.lan_hosts = hosts;
                                    st.last_error = None;
                                }
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                        set_busy(&state, "");
                    }
                }
                UiCommand::SetDistanceConfig {
                    kind,
                    target,
                    env,
                    tx_power_1m_dbm,
                } => {
                    if let Some(c) = client.as_mut() {
                        match c.set_distance_config(kind, &target, env, tx_power_1m_dbm) {
                            Ok(()) => {
                                if let Ok(est) = c.get_distance_estimate() {
                                    if let Ok(mut st) = state.lock() {
                                        st.distance = Some(est);
                                        st.last_error = None;
                                    }
                                }
                                last_lcd_poll = Instant::now() - Duration::from_secs(10);
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::ExecShell(cmdline) => {
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, "Executing shell command...");
                        match c.exec_shell(&cmdline) {
                            Ok(resp) => {
                                if let Ok(mut st) = state.lock() {
                                    st.shell_history.push(format!("uart:~$ {cmdline}"));
                                    if !resp.output.is_empty() {
                                        st.shell_history.push(resp.output.trim_end().to_string());
                                    }
                                    if resp.exit_code != 0 {
                                        st.shell_history
                                            .push(format!("(exit_code={})", resp.exit_code));
                                    }
                                    st.last_error = None;
                                }
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                        set_busy(&state, "");
                    }
                }
                UiCommand::ConnectWifi {
                    ssid,
                    password,
                    security_k,
                } => {
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, &format!("Connecting to {ssid}..."));
                        let q_ssid = shell_quote_arg(&ssid);
                        let (cmd, redacted) = if security_k == 0 {
                            let s = format!("wifi connect -s {q_ssid} -k 0");
                            (s.clone(), s)
                        } else {
                            let q_pass = shell_quote_arg(&password);
                            (
                                format!("wifi connect -s {q_ssid} -p {q_pass} -k {security_k}"),
                                format!("wifi connect -s {q_ssid} -p ******** -k {security_k}"),
                            )
                        };
                        match c.exec_shell(&cmd) {
                            Ok(resp) => {
                                let out_trim = resp.output.trim().to_string();
                                if let Ok(mut st) = state.lock() {
                                    st.shell_history.push(format!("uart:~$ {redacted}"));
                                    if !out_trim.is_empty() {
                                        st.shell_history.push(out_trim.clone());
                                    }
                                    if resp.exit_code == 0 {
                                        st.wifi_notice = Some(if out_trim.is_empty() {
                                            format!("Connecting to '{ssid}' (waiting for DHCP)...")
                                        } else {
                                            out_trim.lines().next().unwrap_or("Connecting...").to_string()
                                        });
                                        st.last_error = None;
                                    } else {
                                        st.last_error = Some(format!(
                                            "wifi connect failed (code {}): {out_trim}",
                                            resp.exit_code
                                        ));
                                    }
                                }
                                last_status_poll = Instant::now() - Duration::from_secs(10);
                                last_telemetry_poll = Instant::now() - Duration::from_secs(10);
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                        set_busy(&state, "");
                    }
                }
                UiCommand::DisconnectWifi => {
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, "Disconnecting Wi-Fi...");
                        match c.exec_shell("wifi disconnect") {
                            Ok(resp) => {
                                if let Ok(mut st) = state.lock() {
                                    st.shell_history.push("uart:~$ wifi disconnect".to_string());
                                    if !resp.output.trim().is_empty() {
                                        st.shell_history.push(resp.output.trim().to_string());
                                    }
                                    st.wifi_notice = Some("Disconnected from Wi-Fi".to_string());
                                    st.last_error = None;
                                }
                                last_status_poll = Instant::now() - Duration::from_secs(10);
                                last_telemetry_poll = Instant::now() - Duration::from_secs(10);
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                        set_busy(&state, "");
                    }
                }
                UiCommand::SdSetLogging {
                    enabled,
                    interval_s,
                } => {
                    if let Some(c) = client.as_mut() {
                        match c.sd_set_logging(enabled, interval_s) {
                            Ok(info) => {
                                if let Ok(mut st) = state.lock() {
                                    st.sd_notice = Some(if info.logging_enabled {
                                        format!("Logging to /SD:/{}", info.active_log_file)
                                    } else {
                                        "RF CSV logging paused".to_string()
                                    });
                                    st.storage = Some(info);
                                    st.last_error = None;
                                }
                                last_status_poll = Instant::now() - Duration::from_secs(10);
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::SdLogSnapshotNow => {
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, "Writing RF snapshot to SD...");
                        match c.sd_log_snapshot_now() {
                            Ok(info) => {
                                if let Ok(mut st) = state.lock() {
                                    st.sd_notice = Some(format!(
                                        "Logged {} rows -> {}",
                                        info.log_entries, info.active_log_file
                                    ));
                                    st.storage = Some(info);
                                    st.last_error = None;
                                }
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                        set_busy(&state, "");
                    }
                }
                UiCommand::SdSaveScreenshot => {
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, "Saving 24-bit BMP to microSD...");
                        match c.sd_save_screenshot() {
                            Ok(resp) => {
                                if let Ok(mut st) = state.lock() {
                                    if resp.ok {
                                        st.sd_notice = Some(format!(
                                            "Saved /SD:/{} ({} B)",
                                            resp.path, resp.size_bytes
                                        ));
                                        st.last_error = None;
                                    } else {
                                        st.last_error = Some(resp.error);
                                    }
                                }
                                last_storage_poll = Instant::now() - Duration::from_secs(10);
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                        set_busy(&state, "");
                    }
                }
                UiCommand::SdSaveConfig => {
                    if let Some(c) = client.as_mut() {
                        match c.sd_save_config() {
                            Ok(resp) => {
                                if let Ok(mut st) = state.lock() {
                                    if resp.ok {
                                        st.sd_notice = Some(resp.message);
                                        st.last_error = None;
                                    } else {
                                        st.last_error = Some(resp.message);
                                    }
                                }
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::SdWriteFile { path, content } => {
                    if let Some(c) = client.as_mut() {
                        match c.sd_write_file(&path, content.as_bytes()) {
                            Ok(resp) => {
                                if let Ok(mut st) = state.lock() {
                                    if resp.ok {
                                        st.sd_notice = Some(format!("Saved /SD:/{path} ({})", resp.message));
                                        st.last_error = None;
                                    } else {
                                        st.last_error = Some(resp.message);
                                    }
                                }
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::SdDeleteFile(path) => {
                    if let Some(c) = client.as_mut() {
                        match c.sd_delete_file(&path) {
                            Ok(resp) => {
                                if let Ok(mut st) = state.lock() {
                                    let already_gone = !resp.ok
                                        && (resp.message.contains("(-2)")
                                            || resp.message.to_ascii_lowercase().contains("not found"));
                                    if resp.ok {
                                        st.sd_notice = Some(resp.message);
                                        st.last_error = None;
                                    } else if already_gone {
                                        st.sd_notice =
                                            Some(format!("Already cleared (no {path} on SD)"));
                                        st.last_error = None;
                                    } else {
                                        st.last_error = Some(resp.message);
                                    }
                                }
                            }
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::EnterUsbDriveMode => {
                    if let Some(c) = client.as_mut() {
                        match c.enter_usb_drive_mode() {
                            Ok(resp) if resp.ok => {
                                client = None;
                                auto_reconnect_until = Some(Instant::now() + Duration::from_secs(20));
                                last_reconnect_try = Instant::now();
                                if let Ok(mut st) = state.lock() {
                                    st.connected = false;
                                    st.sd_notice = Some(resp.message);
                                    st.busy_note = "Switching to USB Flash Drive Mode...".to_string();
                                    st.last_error = None;
                                }
                            }
                            Ok(resp) => set_error(&state, Some(resp.message)),
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::ExitUsbDriveMode => {
                    if let Some(c) = client.as_mut() {
                        match c.exit_usb_drive_mode() {
                            Ok(resp) if resp.ok => {
                                client = None;
                                auto_reconnect_until = Some(Instant::now() + Duration::from_secs(20));
                                last_reconnect_try = Instant::now();
                                if let Ok(mut st) = state.lock() {
                                    st.connected = false;
                                    st.sd_notice = Some(resp.message);
                                    st.busy_note = "Returning to RF Lab Mode...".to_string();
                                    st.last_error = None;
                                }
                            }
                            Ok(resp) => set_error(&state, Some(resp.message)),
                            Err(e) => set_error(&state, Some(e)),
                        }
                    }
                }
                UiCommand::EnterSdrMode => {
                    log_event(&state, "EnterSdrMode requested");
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, "Flashing /SD:/apps/sdr.bin to MCUboot slot1...");
                        match c.apply_sd_update("apps/sdr.bin") {
                            Ok(resp) if resp.ok => {
                                log_event(&state, &format!("ApplySdUpdate(apps/sdr.bin) OK: {}", resp.message));
                                client = None;
                                auto_reconnect_until =
                                    Some(Instant::now() + Duration::from_secs(60));
                                // MCUboot SWAP_USING_MOVE takes ~16-19s for 1 MB slot0; wait
                                // until swap completes so we never write into USB mid-swap.
                                last_reconnect_try = Instant::now() + Duration::from_secs(20);
                                if let Ok(mut st) = state.lock() {
                                    st.connected = false;
                                    st.sdr = SdrState::default();
                                    st.ota_notice = Some(resp.message);
                                    st.busy_note =
                                        "MCUboot swapping to SDR Mode (~10s)...".to_string();
                                    st.last_error = None;
                                }
                            }
                            Ok(resp) => {
                                set_error(
                                    &state,
                                    Some(format!(
                                        "{} (stage /SD:/apps/sdr.bin first)",
                                        resp.message
                                    )),
                                );
                                set_busy(&state, "");
                            }
                            Err(e) => {
                                set_error(&state, Some(e));
                                set_busy(&state, "");
                            }
                        }
                    } else {
                        log_event(&state, "EnterSdrMode ignored: not connected in RF Lab Mode");
                    }
                }
                UiCommand::ExitSdrMode => {
                    log_event(&state, "ExitSdrMode requested (sending qRFLAB)");
                    if let Some(mut s) = sdr_session.take() {
                        let _ = s.port.write_all(b"q");
                        let _ = s.port.flush();
                        thread::sleep(Duration::from_millis(120));
                        let _ = s.port.write_all(b"RFLAB\n");
                        let _ = s.port.flush();
                        thread::sleep(Duration::from_millis(150));
                    }
                    auto_reconnect_until = Some(Instant::now() + Duration::from_secs(75));
                    // app-sdr copies 1 MB rflab.bin (~11s) + MCUboot swap (~19s).
                    last_reconnect_try = Instant::now() + Duration::from_secs(32);
                    if let Ok(mut st) = state.lock() {
                        st.connected = false;
                        st.busy_note =
                            "MCUboot swapping back to RF Lab Mode (~20s)...".to_string();
                        st.last_error = None;
                    }
                }
                UiCommand::SdrAdjustGain(delta) => {
                    if let Some(s) = sdr_session.as_mut() {
                        let cmd = if delta >= 0 { b"+" } else { b"-" };
                        let _ = s.port.write_all(cmd);
                    }
                }
                UiCommand::SdrCycleLcdMode => {
                    if let Some(s) = sdr_session.as_mut() {
                        let _ = s.port.write_all(b"m");
                    }
                }
                UiCommand::SdrResetPeaks => {
                    if let Some(s) = sdr_session.as_mut() {
                        let _ = s.port.write_all(b"c");
                    }
                    if let Ok(mut st) = state.lock() {
                        for p in &mut st.sdr.peak_bins {
                            *p = -100.0;
                        }
                    }
                }
                UiCommand::SdrTune { start_khz, step_khz } => {
                    if let Some(s) = sdr_session.as_mut() {
                        let cmd = format!("T{start_khz},{step_khz}\n");
                        let _ = s.port.write_all(cmd.as_bytes());
                        let _ = s.port.flush();
                    }
                }
                UiCommand::SdrSetRbw(mode) => {
                    if let Some(s) = sdr_session.as_mut() {
                        let cmd = format!("W{}", mode.min(2));
                        let _ = s.port.write_all(cmd.as_bytes());
                        let _ = s.port.flush();
                    }
                }
                UiCommand::SdrSetPaused(paused) => {
                    if let Ok(mut st) = state.lock() {
                        st.sdr.paused = paused;
                    }
                }
                UiCommand::ApplySdUpdate(path) => {
                    if let Some(c) = client.as_mut() {
                        set_busy(&state, &format!("Flashing /SD:/{path} to MCUboot slot1..."));
                        match c.apply_sd_update(&path) {
                            Ok(resp) if resp.ok => {
                                client = None;
                                auto_reconnect_until =
                                    Some(Instant::now() + Duration::from_secs(30));
                                last_reconnect_try = Instant::now();
                                if let Ok(mut st) = state.lock() {
                                    st.connected = false;
                                    st.ota_notice = Some(resp.message);
                                    st.busy_note =
                                        "MCUboot swapping firmware & rebooting...".to_string();
                                    st.last_error = None;
                                }
                            }
                            Ok(resp) => {
                                set_error(&state, Some(resp.message));
                                set_busy(&state, "");
                            }
                            Err(e) => {
                                set_error(&state, Some(e));
                                set_busy(&state, "");
                            }
                        }
                    }
                }
                UiCommand::OtaStreamFile(file_path) => {
                    if let Some(c) = client.as_mut() {
                        match std::fs::read(&file_path) {
                            Err(e) => {
                                set_error(&state, Some(format!("Cannot read {file_path}: {e}")));
                            }
                            Ok(data) if data.len() < 64 => {
                                set_error(
                                    &state,
                                    Some(format!("File too small ({} B)", data.len())),
                                );
                            }
                            Ok(data) => {
                                let magic =
                                    u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
                                if magic != 0x96f3_b83d {
                                    set_error(
                                        &state,
                                        Some(format!(
                                            "Not a signed MCUboot image (magic=0x{magic:08x}; expected zephyr.signed.bin)"
                                        )),
                                    );
                                } else {
                                    let total = data.len() as u32;
                                    set_busy(
                                        &state,
                                        &format!("Streaming {} KB to slot1...", total / 1024),
                                    );
                                    if let Ok(mut st) = state.lock() {
                                        st.ota_progress = Some((0, total));
                                        st.ota_notice = None;
                                        st.last_error = None;
                                    }
                                    let mut ok = true;
                                    match c.ota_begin(total) {
                                        Ok(r) if r.ok => {}
                                        Ok(r) => {
                                            set_error(&state, Some(r.message));
                                            ok = false;
                                        }
                                        Err(e) => {
                                            set_error(&state, Some(e));
                                            ok = false;
                                        }
                                    }
                                    const CHUNK: usize = 256;
                                    let mut offset: usize = 0;
                                    while ok && offset < data.len() {
                                        let end = (offset + CHUNK).min(data.len());
                                        match c.ota_write_chunk(offset as u32, &data[offset..end]) {
                                            Ok(r) if r.ok => {
                                                offset = end;
                                                if offset % 4096 == 0 || offset == data.len() {
                                                    if let Ok(mut st) = state.lock() {
                                                        st.ota_progress =
                                                            Some((offset as u32, total));
                                                    }
                                                }
                                            }
                                            Ok(r) => {
                                                let _ = c.ota_abort();
                                                set_error(&state, Some(r.message));
                                                ok = false;
                                            }
                                            Err(e) => {
                                                let _ = c.ota_abort();
                                                set_error(&state, Some(e));
                                                ok = false;
                                            }
                                        }
                                    }
                                    if ok {
                                        match c.ota_finish(true) {
                                            Ok(r) if r.ok => {
                                                client = None;
                                                auto_reconnect_until =
                                                    Some(Instant::now() + Duration::from_secs(30));
                                                last_reconnect_try = Instant::now();
                                                if let Ok(mut st) = state.lock() {
                                                    st.connected = false;
                                                    st.ota_progress = None;
                                                    st.ota_notice = Some(r.message);
                                                    st.busy_note =
                                                        "MCUboot swapping firmware & rebooting..."
                                                            .to_string();
                                                    st.last_error = None;
                                                }
                                            }
                                            Ok(r) => {
                                                set_error(&state, Some(r.message));
                                                set_busy(&state, "");
                                            }
                                            Err(e) => {
                                                set_error(&state, Some(e));
                                                set_busy(&state, "");
                                            }
                                        }
                                    } else {
                                        if let Ok(mut st) = state.lock() {
                                            st.ota_progress = None;
                                        }
                                        set_busy(&state, "");
                                    }
                                }
                            }
                        }
                    }
                }
                UiCommand::RebootToBootloader => {
                    if let Some(c) = client.as_mut() {
                        let _ = c.reboot_to_bootloader();
                    }
                    client = None;
                    if let Ok(mut st) = state.lock() {
                        st.connected = false;
                        st.busy_note = "Rebooted to ESP32-S3 ROM bootloader".to_string();
                    }
                }
            }
        }

        // Auto-reconnect window after switching between RF Lab, USB Drive, and SDR Modes.
        if client.is_none() && sdr_session.is_none() {
            if let Some(deadline) = auto_reconnect_until {
                let now = Instant::now();
                if now >= deadline {
                    auto_reconnect_until = None;
                    set_busy(&state, "");
                } else if now >= last_reconnect_try
                    && now.duration_since(last_reconnect_try) >= Duration::from_millis(1200)
                {
                    last_reconnect_try = now;
                    if let Some(p) = detect_espressif_port() {
                        connect_any(&state, &mut client, &mut sdr_session, &p);
                        if client.is_some() || sdr_session.is_some() {
                            auto_reconnect_until = None;
                            last_status_poll = now - Duration::from_secs(10);
                            last_storage_poll = now - Duration::from_secs(10);
                            last_lcd_poll = now - Duration::from_secs(10);
                            let ports = list_candidate_ports();
                            if let Ok(mut st) = state.lock() {
                                st.available_ports = ports;
                            }
                        }
                    }
                }
            }
        }

        // High-FPS binary spectrum reader when connected in SDR Mode.
        if let Some(s) = sdr_session.as_mut() {
            if !s.poll_frames(&state) {
                sdr_session = None;
                if let Ok(mut st) = state.lock() {
                    st.connected = false;
                }
            }
            continue;
        }

        // Periodic polling when connected.
        if let Some(c) = client.as_mut() {
            let now = Instant::now();
            let mut drop_conn = false;

            if now.duration_since(last_status_poll) >= Duration::from_millis(800) {
                last_status_poll = now;
                match c.get_status() {
                    Ok(status) => {
                        if let Ok(mut st) = state.lock() {
                            st.status = Some(status);
                            st.last_error = None;
                        }
                    }
                    Err(e) => {
                        if e.contains("Serial") {
                            drop_conn = true;
                        }
                        set_error(&state, Some(e));
                    }
                }
            }

            let in_usb_drive = state
                .lock()
                .ok()
                .and_then(|st| st.status.as_ref().map(|s| s.usb_drive_mode))
                .unwrap_or(false);

            if !drop_conn && now.duration_since(last_storage_poll) >= Duration::from_millis(2500) {
                last_storage_poll = now;
                if let Ok(info) = c.get_storage_info() {
                    if let Ok(mut st) = state.lock() {
                        st.storage = Some(info);
                    }
                }
            }

            if !drop_conn
                && !in_usb_drive
                && now.duration_since(last_telemetry_poll) >= Duration::from_millis(1200)
            {
                last_telemetry_poll = now;
                if let Ok(lq) = c.get_link_quality() {
                    if let Ok(mut st) = state.lock() {
                        if lq.connected {
                            st.rssi_history.push_back(lq.rssi);
                        } else if let Some(top_rssi) = st.aps.first().map(|a| a.rssi) {
                            st.rssi_history.push_back(top_rssi);
                        }
                        while st.rssi_history.len() > MAX_RSSI_HISTORY {
                            st.rssi_history.pop_front();
                        }
                        st.link = Some(lq);
                    }
                }
                if let Ok(dist) = c.get_distance_estimate() {
                    if let Ok(mut st) = state.lock() {
                        st.distance = Some(dist);
                    }
                }
            }

            if !drop_conn
                && !in_usb_drive
                && now.duration_since(last_channel_poll) >= Duration::from_secs(3)
            {
                last_channel_poll = now;
                if let Ok(rep) = c.get_channel_report() {
                    if let Ok(mut st) = state.lock() {
                        record_channel_report(&mut st, rep);
                    }
                }
            }

            if !drop_conn
                && mirror_enabled
                && now.duration_since(last_lcd_poll) >= Duration::from_millis(450)
            {
                last_lcd_poll = now;
                let t0 = Instant::now();
                if let Ok((w, h, rgba)) = c.capture_screen_rgba() {
                    frame_seq += 1;
                    let ms = t0.elapsed().as_millis() as u32;
                    if let Ok(mut st) = state.lock() {
                        st.lcd_frame = Some(FrameBuffer {
                            width: w,
                            height: h,
                            rgba,
                            seq: frame_seq,
                            capture_ms: ms,
                        });
                    }
                }
            }

            if !drop_conn {
                c.drain_logs(&mut log_buf);
                push_logs(&state, &mut log_buf);
            }

            if drop_conn {
                client = None;
                if let Ok(mut st) = state.lock() {
                    st.connected = false;
                }
            }
        }

        thread::sleep(Duration::from_millis(30));
    }
}

/// Wraps an argument in double quotes for Zephyr shell, escaping `\` and `"`.
pub fn shell_quote_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        if ch == '\\' || ch == '"' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

struct SdrSession {
    port: Box<dyn serialport::SerialPort>,
    buf: Vec<u8>,
    fps_frames: u32,
    fps_window_start: Instant,
}

fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if (crc & 0x8000) != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

#[derive(Debug, PartialEq)]
struct ParsedSdrFrame {
    start_khz: u32,
    step_khz: u32,
    rx_gain: u8,
    lcd_mode: u8,
    rbw_mode: u8,
    seq: u32,
    floor_dbm: f32,
    bins: Vec<f32>,
}

/// Extracts and CRC16-CCITT-validates the next `SDR2` (high-res) or `SDR1`
/// (legacy 80-bin) binary frame from `buf`, resyncing past garbage bytes.
fn parse_next_sdr_frame(buf: &mut Vec<u8>) -> Option<ParsedSdrFrame> {
    while buf.len() >= 26 {
        let mut found = None;
        for i in 0..=buf.len().saturating_sub(4) {
            if &buf[i..i + 3] == b"SDR" {
                if buf[i + 3] == b'2' {
                    found = Some((i, 2u8));
                    break;
                } else if buf[i + 3] == b'1' {
                    found = Some((i, 1u8));
                    break;
                }
            }
        }
        let Some((pos, ver)) = found else {
            let keep = buf.len().saturating_sub(3);
            buf.drain(..keep);
            return None;
        };
        if pos > 0 {
            buf.drain(..pos);
        }

        if ver == 2 {
            if buf.len() < 26 {
                return None;
            }
            let num_bins = u16::from_le_bytes([buf[12], buf[13]]) as usize;
            if num_bins == 0 || num_bins > 1024 {
                buf.drain(..1);
                continue;
            }
            let pkt_len = 24 + num_bins + 2;
            if buf.len() < pkt_len {
                return None;
            }
            let crc_want = u16::from_le_bytes([buf[24 + num_bins], buf[24 + num_bins + 1]]);
            if crc16_ccitt(&buf[..24 + num_bins]) != crc_want {
                buf.drain(..1);
                continue;
            }
            let start_khz = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
            let step_khz = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
            let rx_gain = buf[14];
            let flags = buf[15];
            let lcd_mode = flags & 0x03;
            let rbw_mode = (flags >> 2) & 0x03;
            let seq = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]);
            let floor_qdb = i16::from_le_bytes([buf[20], buf[21]]);
            let mut bins = Vec::with_capacity(num_bins);
            for i in 0..num_bins {
                bins.push(-100.0 + buf[24 + i] as f32 * 0.25);
            }
            buf.drain(..pkt_len);
            return Some(ParsedSdrFrame {
                start_khz,
                step_khz,
                rx_gain,
                lcd_mode,
                rbw_mode,
                seq,
                floor_dbm: floor_qdb as f32 / 4.0,
                bins,
            });
        } else {
            const FRAME_LEN: usize = 96;
            if buf.len() < FRAME_LEN {
                return None;
            }
            let crc_want = u16::from_le_bytes([buf[94], buf[95]]);
            if crc16_ccitt(&buf[..94]) != crc_want {
                buf.drain(..1);
                continue;
            }
            let start_mhz = u16::from_le_bytes([buf[4], buf[5]]) as u32;
            let num_bins = (buf[6] as usize).clamp(1, 80);
            let rx_gain = buf[7];
            let seq = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
            let lcd_mode = buf[92];
            let mut bins = Vec::with_capacity(num_bins);
            for i in 0..num_bins {
                bins.push((buf[12 + i] as i8) as f32);
            }
            buf.drain(..FRAME_LEN);
            let mut sorted = bins.clone();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let floor_dbm = sorted[num_bins / 4];
            return Some(ParsedSdrFrame {
                start_khz: start_mhz * 1000,
                step_khz: 1000,
                rx_gain,
                lcd_mode,
                rbw_mode: 2,
                seq,
                floor_dbm,
                bins,
            });
        }
    }
    None
}

impl SdrSession {
    fn poll_frames(&mut self, state: &Arc<Mutex<SharedState>>) -> bool {
        let mut tmp = [0u8; 1024];
        match self.port.read(&mut tmp) {
            Ok(n) if n > 0 => self.buf.extend_from_slice(&tmp[..n]),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => return false,
        }

        let mut parsed_any = false;
        while let Some(ParsedSdrFrame {
            start_khz,
            step_khz,
            rx_gain,
            lcd_mode,
            rbw_mode,
            seq,
            floor_dbm: floor_f32,
            bins,
        }) = parse_next_sdr_frame(&mut self.buf)
        {

            self.fps_frames += 1;
            let elapsed = self.fps_window_start.elapsed().as_secs_f32();
            let mut new_fps: Option<f32> = None;
            if elapsed >= 0.5 {
                new_fps = Some(self.fps_frames as f32 / elapsed);
                self.fps_frames = 0;
                self.fps_window_start = Instant::now();
            }

            let mut peak_idx = 0usize;
            for (i, &v) in bins.iter().enumerate() {
                if v > bins[peak_idx] {
                    peak_idx = i;
                }
            }
            let peak_freq_f32 = (start_khz as f32 + peak_idx as f32 * step_khz as f32) / 1000.0;
            let peak_dbm_f32 = bins[peak_idx];

            if let Ok(mut st) = state.lock() {
                if let Some(fps) = new_fps {
                    st.sdr.fps = fps;
                }
                st.sdr.rx_gain = rx_gain;
                st.sdr.lcd_mode = lcd_mode;
                st.sdr.rbw_mode = rbw_mode;
                st.sdr.seq = seq;
                if !st.sdr.paused {
                    let geometry_changed = st.sdr.bins.len() != bins.len()
                        || st.sdr.start_khz != start_khz
                        || st.sdr.step_khz != step_khz;
                    if geometry_changed {
                        st.sdr.start_khz = start_khz;
                        st.sdr.step_khz = step_khz;
                        st.sdr.start_mhz = (start_khz / 1000) as u16;
                        st.sdr.avg_bins = bins.clone();
                        st.sdr.peak_bins = bins.clone();
                        st.sdr.waterfall.clear();
                    } else {
                        for (i, &v) in bins.iter().enumerate() {
                            st.sdr.avg_bins[i] = st.sdr.avg_bins[i] * 0.85 + v * 0.15;
                            if v > st.sdr.peak_bins[i] {
                                st.sdr.peak_bins[i] = v;
                            }
                        }
                    }
                    st.sdr.bins = bins.clone();
                    st.sdr.peak_freq_f32 = peak_freq_f32;
                    st.sdr.peak_freq_mhz = peak_freq_f32.round() as u16;
                    st.sdr.peak_dbm_f32 = peak_dbm_f32;
                    st.sdr.peak_dbm = peak_dbm_f32.round() as i8;
                    st.sdr.floor_dbm_f32 = floor_f32;
                    st.sdr.floor_dbm = floor_f32.round() as i8;
                    st.sdr.waterfall.push_front(bins);
                    while st.sdr.waterfall.len() > MAX_SDR_WF_ROWS {
                        st.sdr.waterfall.pop_back();
                    }
                    st.sdr.wf_seq = st.sdr.wf_seq.wrapping_add(1);
                }
            }
            parsed_any = true;
        }
        if !parsed_any && self.buf.len() > 8192 {
            self.buf.clear();
        }
        true
    }
}

fn try_connect_sdr(
    state: &Arc<Mutex<SharedState>>,
    sdr_session: &mut Option<SdrSession>,
    port_name: &str,
) -> bool {
    let Ok(mut port) = serialport::new(port_name, DEFAULT_BAUD)
        .timeout(Duration::from_millis(40))
        .open()
    else {
        return false;
    };
    // Stop any existing stream and send ping 'p' to verify app-sdr firmware.
    let _ = port.write_all(b"qp");
    let _ = port.flush();

    let start = Instant::now();
    let deadline = start + Duration::from_millis(550);
    let mut retried = false;
    let mut probe_buf = Vec::new();
    let mut tmp = [0u8; 256];
    let mut sdr_ver = 0u8;
    while Instant::now() < deadline {
        if !retried && start.elapsed() >= Duration::from_millis(260) {
            retried = true;
            let _ = port.write_all(b"qp");
            let _ = port.flush();
        }
        match port.read(&mut tmp) {
            Ok(n) if n > 0 => {
                probe_buf.extend_from_slice(&tmp[..n]);
                if probe_buf.windows(13).any(|w| w == b"T-DONGLE-SDR2")
                    || probe_buf.windows(4).any(|w| w == b"SDR2")
                {
                    sdr_ver = 2;
                    break;
                }
                if probe_buf.windows(12).any(|w| w == b"T-DONGLE-SDR")
                    || probe_buf.windows(4).any(|w| w == b"SDR1")
                {
                    sdr_ver = 1;
                    break;
                }
            }
            _ => {}
        }
    }

    if sdr_ver == 0 {
        let _ = port.clear(serialport::ClearBuffer::Output);
        return false;
    }

    // Start high-res SDR2 (160-bin 0.25 dB) if supported, else legacy SDR1.
    let _ = port.write_all(if sdr_ver >= 2 { b"B" } else { b"b" });
    let _ = port.flush();
    let _ = port.set_timeout(Duration::from_millis(25));

    if let Ok(mut st) = state.lock() {
        st.connected = true;
        st.device_mode = DeviceMode::Sdr;
        st.active_port = port_name.to_string();
        st.last_error = None;
        st.busy_note.clear();
    }
    *sdr_session = Some(SdrSession {
        port,
        buf: Vec::with_capacity(512),
        fps_frames: 0,
        fps_window_start: Instant::now(),
    });
    true
}

fn connect_any(
    state: &Arc<Mutex<SharedState>>,
    client: &mut Option<RpcClient>,
    sdr_session: &mut Option<SdrSession>,
    port_name: &str,
) {
    // Drop any previous handle before reopening the port.
    *client = None;
    if let Some(mut s) = sdr_session.take() {
        let _ = s.port.write_all(b"q");
    }

    set_busy(state, &format!("Connecting to {port_name}..."));
    log_event(state, &format!("Probing {port_name} (SDR first, then RF Lab RPC)"));
    // 1. Probe SDR Mode first (fast 250 ms 'qp' check — harmless to RF Lab's
    //    HDLC decoder, and avoids sending Pigweed 'R' packets into SDR Mode).
    if try_connect_sdr(state, sdr_session, port_name) {
        log_event(state, &format!("Connected in SDR Mode on {port_name}"));
        return;
    }

    // 2. Otherwise connect in RF Lab Mode (Pigweed HDLC RPC).
    if let Ok(mut c) = RpcClient::open(port_name, DEFAULT_BAUD) {
        if let Ok(status) = c.get_status() {
            log_event(
                state,
                &format!(
                    "Connected in RF Lab Mode on {port_name} (uptime={}ms, usb_drive={})",
                    status.uptime_ms, status.usb_drive_mode
                ),
            );
            let in_usb_drive = status.usb_drive_mode;
            let storage = c.get_storage_info().ok();
            let ota = c.get_ota_info().ok();
            let channels = if in_usb_drive {
                None
            } else {
                c.get_channel_report().ok()
            };
            let link = if in_usb_drive {
                None
            } else {
                c.get_link_quality().ok()
            };
            let dist = if in_usb_drive {
                None
            } else {
                c.get_distance_estimate().ok()
            };
            if let Ok(mut st) = state.lock() {
                st.connected = true;
                st.device_mode = DeviceMode::RfLab;
                st.active_port = c.port_name().to_string();
                st.status = Some(status);
                st.storage = storage;
                st.ota = ota;
                st.ota_progress = None;
                if let Some(r) = channels {
                    record_channel_report(&mut st, r);
                }
                st.link = link;
                st.distance = dist;
                st.last_error = None;
                st.busy_note.clear();
            }
            *client = Some(c);
            return;
        }
    }

    if let Ok(mut st) = state.lock() {
        st.connected = false;
        st.busy_note.clear();
        st.last_error = Some(format!(
            "Opened {port_name}, but neither RF Lab RPC nor SDR Mode responded."
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_sdr2_packet(
        start_khz: u32,
        step_khz: u32,
        rx_gain: u8,
        lcd_mode: u8,
        rbw_mode: u8,
        seq: u32,
        floor_qdb: i16,
        qdb_bins: &[u8],
    ) -> Vec<u8> {
        let mut p = Vec::with_capacity(24 + qdb_bins.len() + 2);
        p.extend_from_slice(b"SDR2");
        p.extend_from_slice(&start_khz.to_le_bytes());
        p.extend_from_slice(&step_khz.to_le_bytes());
        p.extend_from_slice(&(qdb_bins.len() as u16).to_le_bytes());
        p.push(rx_gain);
        p.push((lcd_mode & 0x03) | ((rbw_mode & 0x03) << 2));
        p.extend_from_slice(&seq.to_le_bytes());
        p.extend_from_slice(&floor_qdb.to_le_bytes());
        p.extend_from_slice(&0u16.to_le_bytes());
        p.extend_from_slice(qdb_bins);
        let crc = crc16_ccitt(&p);
        p.extend_from_slice(&crc.to_le_bytes());
        p
    }

    fn build_sdr1_packet(start_mhz: u16, rx_gain: u8, seq: u32, lcd_mode: u8, bins: &[i8; 80]) -> Vec<u8> {
        let mut p = Vec::with_capacity(96);
        p.extend_from_slice(b"SDR1");
        p.extend_from_slice(&start_mhz.to_le_bytes());
        p.push(80u8);
        p.push(rx_gain);
        p.extend_from_slice(&seq.to_le_bytes());
        for &b in bins {
            p.push(b as u8);
        }
        p.push(lcd_mode);
        p.push(0);
        let crc = crc16_ccitt(&p);
        p.extend_from_slice(&crc.to_le_bytes());
        p
    }

    #[test]
    fn parses_sdr2_quarter_db_and_resyncs_past_garbage() {
        let mut qbins = vec![48u8; 160]; // -100 + 48*0.25 = -88.0 dBm
        qbins[70] = 162; // -100 + 162*0.25 = -59.5 dBm
        let pkt = build_sdr2_packet(2_402_000, 500, 60, 2, 1, 42, -352, &qbins);
        assert_eq!(pkt.len(), 186);

        let mut buf = vec![0xAA, 0x55, b'S', b'D', 0x00]; // garbage prefix
        buf.extend_from_slice(&pkt);

        let f = parse_next_sdr_frame(&mut buf).expect("valid SDR2 frame");
        assert_eq!(f.start_khz, 2_402_000);
        assert_eq!(f.step_khz, 500);
        assert_eq!(f.rx_gain, 60);
        assert_eq!(f.lcd_mode, 2);
        assert_eq!(f.rbw_mode, 1);
        assert_eq!(f.seq, 42);
        assert!((f.floor_dbm - (-88.0)).abs() < 1e-4);
        assert_eq!(f.bins.len(), 160);
        assert!((f.bins[0] - (-88.0)).abs() < 1e-4);
        assert!((f.bins[70] - (-59.5)).abs() < 1e-4);
        assert!(buf.is_empty());
    }

    #[test]
    fn rejects_corrupted_sdr2_crc_and_recovers_next_frame() {
        let qbins = vec![60u8; 160];
        let mut bad = build_sdr2_packet(2_427_000, 125, 48, 0, 0, 1, -340, &qbins);
        bad[50] ^= 0xFF; // corrupt payload
        let good = build_sdr2_packet(2_427_000, 125, 48, 0, 0, 2, -340, &qbins);

        let mut buf = Vec::new();
        buf.extend_from_slice(&bad);
        buf.extend_from_slice(&good);

        let f = parse_next_sdr_frame(&mut buf).expect("recovers second frame");
        assert_eq!(f.seq, 2);
        assert_eq!(f.step_khz, 125);
        assert!(buf.is_empty());
    }

    #[test]
    fn parses_legacy_sdr1_frame_and_buffers_truncated() {
        let mut bins = [-86i8; 80];
        bins[35] = -52;
        let pkt = build_sdr1_packet(2402, 56, 7, 1, &bins);
        assert_eq!(pkt.len(), 96);

        // Truncated frame must return None without losing buffered bytes
        let mut buf = pkt[..60].to_vec();
        assert!(parse_next_sdr_frame(&mut buf).is_none());
        assert_eq!(buf.len(), 60);

        buf.extend_from_slice(&pkt[60..]);
        let f = parse_next_sdr_frame(&mut buf).expect("complete SDR1 frame");
        assert_eq!(f.start_khz, 2_402_000);
        assert_eq!(f.step_khz, 1000);
        assert_eq!(f.seq, 7);
        assert_eq!(f.rbw_mode, 2);
        assert!((f.bins[35] - (-52.0)).abs() < 1e-4);
        assert!(buf.is_empty());
    }
}
