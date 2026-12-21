//! Background serial + Pigweed RPC worker thread keeping the egui UI at 60 FPS.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::proto::*;
use crate::rpc_client::{detect_espressif_port, list_candidate_ports, RpcClient, DEFAULT_BAUD};

pub const MAX_WATERFALL_ROWS: usize = 120;
pub const MAX_RSSI_HISTORY: usize = 120;
pub const MAX_LOG_LINES: usize = 400;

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
    pub active_port: String,
    pub available_ports: Vec<String>,
    pub busy_note: String,
    pub last_error: Option<String>,

    pub status: Option<StatusResponse>,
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
    RebootToBootloader,
}

pub struct WorkerHandle {
    pub state: Arc<Mutex<SharedState>>,
    tx: Sender<UiCommand>,
}

impl WorkerHandle {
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
        st.last_error = err;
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
    let mut mirror_enabled = true;
    let mut log_buf = Vec::new();
    let mut frame_seq: u64 = 0;

    let mut last_status_poll = Instant::now() - Duration::from_secs(10);
    let mut last_telemetry_poll = Instant::now() - Duration::from_secs(10);
    let mut last_channel_poll = Instant::now() - Duration::from_secs(10);
    let mut last_lcd_poll = Instant::now() - Duration::from_secs(10);

    // Try auto-connecting at startup.
    let start_port = initial_port.or_else(detect_espressif_port);
    if let Some(p) = start_port {
        connect_client(&state, &mut client, &p);
    }

    loop {
        // Process all queued UI commands immediately.
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                UiCommand::Connect(port_opt) => {
                    let target = port_opt.or_else(detect_espressif_port);
                    if let Some(p) = target {
                        connect_client(&state, &mut client, &p);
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

            if !drop_conn && now.duration_since(last_telemetry_poll) >= Duration::from_millis(1200)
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

            if !drop_conn && now.duration_since(last_channel_poll) >= Duration::from_secs(3) {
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

fn connect_client(
    state: &Arc<Mutex<SharedState>>,
    client: &mut Option<RpcClient>,
    port_name: &str,
) {
    set_busy(state, &format!("Connecting to {port_name}..."));
    match RpcClient::open(port_name, DEFAULT_BAUD) {
        Ok(mut c) => {
            // Confirm RPC responsiveness immediately.
            match c.get_status() {
                Ok(status) => {
                    let channels = c.get_channel_report().ok();
                    let link = c.get_link_quality().ok();
                    let dist = c.get_distance_estimate().ok();
                    if let Ok(mut st) = state.lock() {
                        st.connected = true;
                        st.active_port = c.port_name().to_string();
                        st.status = Some(status);
                        if let Some(r) = channels {
                            record_channel_report(&mut st, r);
                        }
                        st.link = link;
                        st.distance = dist;
                        st.last_error = None;
                        st.busy_note.clear();
                    }
                    *client = Some(c);
                }
                Err(e) => {
                    if let Ok(mut st) = state.lock() {
                        st.connected = false;
                        st.busy_note.clear();
                        st.last_error = Some(format!(
                            "Opened {port_name}, but RPC did not respond ({e}). If in Zephyr shell, type 'rpc' or press Ctrl+]."
                        ));
                    }
                }
            }
        }
        Err(e) => {
            if let Ok(mut st) = state.lock() {
                st.connected = false;
                st.busy_note.clear();
                st.last_error = Some(e);
            }
        }
    }
}
