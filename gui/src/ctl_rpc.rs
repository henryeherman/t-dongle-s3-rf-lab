//! Local Unix-socket JSON control RPC server & CLI client (`--ctl`) for
//! driving, logging, and inspecting T-Dongle S3 Studio from scripts or agents.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::proto::DisplayView;
use crate::worker::{DeviceMode, SharedState, UiCommand, WorkerHandle};

pub const DEFAULT_CTL_SOCKET: &str = "/tmp/tdongle-studio.sock";

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_opt_str(opt: &Option<String>) -> String {
    match opt {
        Some(s) => json_escape(s),
        None => "null".to_string(),
    }
}

fn format_status_json(st: &SharedState) -> String {
    let mode = match st.device_mode {
        DeviceMode::RfLab => "rflab",
        DeviceMode::Sdr => "sdr",
    };
    let (uptime_ms, view_name, usb_drive_mode, ipv4, sd_mounted) = match st.status.as_ref() {
        Some(s) => (
            s.uptime_ms,
            DisplayView::from_i32(s.active_view).label(),
            s.usb_drive_mode,
            s.ipv4.as_str(),
            s.sd_mounted,
        ),
        None => (0, "unknown", false, "", false),
    };
    format!(
        "{{\"ok\":true,\"connected\":{},\"device_mode\":{},\"active_port\":{},\"busy_note\":{},\"last_error\":{},\"sd_notice\":{},\"ota_notice\":{},\"uptime_ms\":{},\"view\":{},\"usb_drive_mode\":{},\"sd_mounted\":{},\"ipv4\":{},\"sdr\":{{\"seq\":{},\"fps\":{:.1},\"rx_gain\":{},\"lcd_mode\":{},\"peak_freq_mhz\":{},\"peak_dbm\":{},\"floor_dbm\":{},\"paused\":{}}},\"studio_events_count\":{},\"device_logs_count\":{}}}",
        st.connected,
        json_escape(mode),
        json_escape(&st.active_port),
        json_escape(&st.busy_note),
        json_opt_str(&st.last_error),
        json_opt_str(&st.sd_notice),
        json_opt_str(&st.ota_notice),
        uptime_ms,
        json_escape(view_name),
        usb_drive_mode,
        sd_mounted,
        json_escape(ipv4),
        st.sdr.seq,
        st.sdr.fps,
        st.sdr.rx_gain,
        st.sdr.lcd_mode,
        st.sdr.peak_freq_mhz,
        st.sdr.peak_dbm,
        st.sdr.floor_dbm,
        st.sdr.paused,
        st.studio_events.len(),
        st.logs.len(),
    )
}

fn format_logs_json(st: &SharedState, limit: usize) -> String {
    let ev_start = st.studio_events.len().saturating_sub(limit);
    let events: Vec<String> = st
        .studio_events
        .iter()
        .skip(ev_start)
        .map(|s| json_escape(s))
        .collect();
    let dl_start = st.logs.len().saturating_sub(limit);
    let dev_logs: Vec<String> = st
        .logs
        .iter()
        .skip(dl_start)
        .map(|s| json_escape(s))
        .collect();
    format!(
        "{{\"ok\":true,\"studio_events\":[{}],\"device_logs\":[{}]}}",
        events.join(","),
        dev_logs.join(",")
    )
}

fn parse_view_name(name: &str) -> Option<DisplayView> {
    match name.to_ascii_lowercase().as_str() {
        "pet" => Some(DisplayView::Pet),
        "channels" => Some(DisplayView::Channels),
        "waterfall" => Some(DisplayView::Waterfall),
        "aps" => Some(DisplayView::Aps),
        "link" => Some(DisplayView::Link),
        "distance" => Some(DisplayView::Distance),
        "ble" => Some(DisplayView::Ble),
        "overview" => Some(DisplayView::Overview),
        _ => None,
    }
}

fn handle_command(
    line: &str,
    state: &Arc<Mutex<SharedState>>,
    worker: &WorkerHandle,
    quit_flag: &Arc<Mutex<bool>>,
) -> String {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return "{\"ok\":false,\"error\":\"empty command\"}".to_string();
    }
    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next().unwrap_or("");
    let arg = parts.next();

    match cmd {
        "status" => {
            let st = state.lock().unwrap();
            format_status_json(&st)
        }
        "logs" => {
            let limit = arg.and_then(|s| s.parse::<usize>().ok()).unwrap_or(50);
            let st = state.lock().unwrap();
            format_logs_json(&st, limit)
        }
        "connect" => {
            worker.send(UiCommand::Connect(arg.map(|s| s.to_string())));
            "{\"ok\":true,\"action\":\"connect\"}".to_string()
        }
        "disconnect" => {
            worker.send(UiCommand::Disconnect);
            "{\"ok\":true,\"action\":\"disconnect\"}".to_string()
        }
        "enter-sdr" => {
            worker.send(UiCommand::EnterSdrMode);
            "{\"ok\":true,\"action\":\"enter-sdr\"}".to_string()
        }
        "exit-sdr" => {
            worker.send(UiCommand::ExitSdrMode);
            "{\"ok\":true,\"action\":\"exit-sdr\"}".to_string()
        }
        "enter-usb" => {
            worker.send(UiCommand::EnterUsbDriveMode);
            "{\"ok\":true,\"action\":\"enter-usb\"}".to_string()
        }
        "exit-usb" => {
            worker.send(UiCommand::ExitUsbDriveMode);
            "{\"ok\":true,\"action\":\"exit-usb\"}".to_string()
        }
        "view" => {
            if let Some(v) = arg.and_then(parse_view_name) {
                worker.send(UiCommand::SetView(v));
                format!("{{\"ok\":true,\"action\":\"view\",\"view\":{}}}", json_escape(v.label()))
            } else {
                "{\"ok\":false,\"error\":\"usage: view <pet|channels|waterfall|aps|link|distance|ble|overview>\"}".to_string()
            }
        }
        "sdr-gain" => match arg {
            Some("+") | Some("up") => {
                worker.send(UiCommand::SdrAdjustGain(4));
                "{\"ok\":true,\"action\":\"sdr-gain\",\"delta\":4}".to_string()
            }
            Some("-") | Some("down") => {
                worker.send(UiCommand::SdrAdjustGain(-4));
                "{\"ok\":true,\"action\":\"sdr-gain\",\"delta\":-4}".to_string()
            }
            _ => "{\"ok\":false,\"error\":\"usage: sdr-gain <+|->\"}".to_string(),
        },
        "sdr-mode" => {
            worker.send(UiCommand::SdrCycleLcdMode);
            "{\"ok\":true,\"action\":\"sdr-mode\"}".to_string()
        }
        "sdr-reset-peaks" => {
            worker.send(UiCommand::SdrResetPeaks);
            "{\"ok\":true,\"action\":\"sdr-reset-peaks\"}".to_string()
        }
        "sdr-pause" => {
            worker.send(UiCommand::SdrSetPaused(true));
            "{\"ok\":true,\"action\":\"sdr-pause\"}".to_string()
        }
        "sdr-resume" => {
            worker.send(UiCommand::SdrSetPaused(false));
            "{\"ok\":true,\"action\":\"sdr-resume\"}".to_string()
        }
        "scan-wifi" => {
            worker.send(UiCommand::ScanWifi);
            "{\"ok\":true,\"action\":\"scan-wifi\"}".to_string()
        }
        "scan-ble" => {
            worker.send(UiCommand::ScanBle);
            "{\"ok\":true,\"action\":\"scan-ble\"}".to_string()
        }
        "shell" => {
            let rest = trimmed.strip_prefix("shell").unwrap_or("").trim();
            if rest.is_empty() {
                "{\"ok\":false,\"error\":\"usage: shell <zephyr command>\"}".to_string()
            } else {
                worker.send(UiCommand::ExecShell(rest.to_string()));
                format!("{{\"ok\":true,\"action\":\"shell\",\"cmd\":{}}}", json_escape(rest))
            }
        }
        "quit" => {
            worker.send(UiCommand::Disconnect);
            if let Ok(mut q) = quit_flag.lock() {
                *q = true;
            }
            "{\"ok\":true,\"action\":\"quit\"}".to_string()
        }
        "help" => {
            "{\"ok\":true,\"commands\":[\"status\",\"logs [N]\",\"connect [port]\",\"disconnect\",\"enter-sdr\",\"exit-sdr\",\"enter-usb\",\"exit-usb\",\"view <name>\",\"sdr-gain <+|->\",\"sdr-mode\",\"sdr-reset-peaks\",\"sdr-pause\",\"sdr-resume\",\"scan-wifi\",\"scan-ble\",\"shell <cmd>\",\"quit\"]}".to_string()
        }
        other => format!(
            "{{\"ok\":false,\"error\":{}}}",
            json_escape(&format!("unknown command '{other}' (try 'help')"))
        ),
    }
}

/// Spawns the local Unix-socket control RPC server thread.
pub fn spawn_ctl_server(
    socket_path: String,
    worker: WorkerHandle,
    quit_flag: Arc<Mutex<bool>>,
) {
    let state = Arc::clone(&worker.state);
    thread::spawn(move || {
        let p = Path::new(&socket_path);
        if p.exists() {
            let _ = std::fs::remove_file(p);
        }
        let Ok(listener) = UnixListener::bind(p) else {
            return;
        };
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let resp = handle_command(&line, &state, &worker, &quit_flag);
                let mut writer = &stream;
                let _ = writeln!(writer, "{resp}");
                let _ = writer.flush();
            }
        }
    });
}

/// Sends a single control RPC command to a running T-Dongle S3 Studio instance.
pub fn send_ctl_command(socket_path: &str, cmd_line: &str) -> Result<String, String> {
    let mut stream = UnixStream::connect(socket_path).map_err(|e| {
        format!("Failed to connect to Studio control socket {socket_path}: {e} (is tdongle-gui running?)")
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    writeln!(stream, "{cmd_line}").map_err(|e| format!("Write failed: {e}"))?;
    stream.flush().map_err(|e| format!("Flush failed: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader
        .read_line(&mut resp)
        .map_err(|e| format!("Read failed: {e}"))?;
    Ok(resp.trim().to_string())
}
