//! Local Unix-socket JSON control RPC server & CLI client (`--ctl`) for
//! driving, logging, and inspecting T-Dongle S3 Studio from scripts or agents.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::proto::DisplayView;
use crate::sdr_view::{SdrPalette, SdrUiAction};
use crate::tutor_overlay::{HighlightOverlay, HighlightTarget};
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
    let (tutor_active, tutor_acked, tutor_seq) = match st.tutor.card.as_ref() {
        Some(c) => (true, c.acked, c.seq),
        None => (false, false, st.tutor.next_seq),
    };
    let highlight_active = st.tutor.highlight.is_some();
    format!(
        "{{\"ok\":true,\"connected\":{},\"device_mode\":{},\"active_port\":{},\"busy_note\":{},\"last_error\":{},\"sd_notice\":{},\"ota_notice\":{},\"uptime_ms\":{},\"view\":{},\"usb_drive_mode\":{},\"sd_mounted\":{},\"ipv4\":{},\"sdr\":{{\"seq\":{},\"fps\":{:.1},\"start_khz\":{},\"step_khz\":{},\"rbw_mode\":{},\"rx_gain\":{},\"lcd_mode\":{},\"peak_freq_mhz\":{},\"peak_dbm\":{},\"floor_dbm\":{},\"paused\":{}}},\"tutor\":{{\"highlight_active\":{},\"card_active\":{},\"acked\":{},\"seq\":{}}},\"studio_events_count\":{},\"device_logs_count\":{}}}",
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
        st.sdr.start_khz,
        st.sdr.step_khz,
        st.sdr.rbw_mode,
        st.sdr.rx_gain,
        st.sdr.lcd_mode,
        st.sdr.peak_freq_mhz,
        st.sdr.peak_dbm,
        st.sdr.floor_dbm,
        st.sdr.paused,
        highlight_active,
        tutor_active,
        tutor_acked,
        tutor_seq,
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
        "hunt_wifi" | "hunt-wifi" => Some(DisplayView::HuntWifi),
        "hunt_ble" | "hunt-ble" => Some(DisplayView::HuntBle),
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
                "{\"ok\":false,\"error\":\"usage: view <pet|channels|waterfall|aps|link|distance|ble|overview|hunt_wifi|hunt_ble>\"}".to_string()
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
        "sdr-tune" => {
            let rest = trimmed.strip_prefix("sdr-tune").unwrap_or("").trim();
            let toks: Vec<&str> = rest.split_whitespace().collect();
            if toks.len() >= 2 {
                if let (Ok(sk), Ok(st)) = (toks[0].parse::<u32>(), toks[1].parse::<u32>()) {
                    worker.send(UiCommand::SdrTune { start_khz: sk, step_khz: st });
                    return format!("{{\"ok\":true,\"action\":\"sdr-tune\",\"start_khz\":{sk},\"step_khz\":{st}}}");
                }
            }
            "{\"ok\":false,\"error\":\"usage: sdr-tune <start_khz> <step_khz>\"}".to_string()
        }
        "sdr-span" => {
            let preset = match arg.unwrap_or("").to_ascii_lowercase().as_str() {
                "80m" | "full" => Some((2_402_000u32, 500u32)),
                "40m" => Some((2_417_000, 250)),
                "ch1" => Some((2_402_000, 125)),
                "ch6" | "20m" => Some((2_427_000, 125)),
                "ch11" => Some((2_452_000, 125)),
                "ble37" => Some((2_400_000, 32)),
                "ble38" | "5m" => Some((2_423_500, 32)),
                "ble39" => Some((2_477_500, 32)),
                _ => None,
            };
            if let Some((sk, st)) = preset {
                worker.send(UiCommand::SdrTune { start_khz: sk, step_khz: st });
                format!("{{\"ok\":true,\"action\":\"sdr-span\",\"start_khz\":{sk},\"step_khz\":{st}}}")
            } else {
                "{\"ok\":false,\"error\":\"usage: sdr-span <80m|40m|ch1|ch6|ch11|ble37|ble38|ble39>\"}".to_string()
            }
        }
        "sdr-rbw" => {
            let mode = match arg.unwrap_or("").to_ascii_lowercase().as_str() {
                "0" | "narrow" => Some(0u8),
                "1" | "med" | "medium" => Some(1u8),
                "2" | "wide" => Some(2u8),
                _ => None,
            };
            if let Some(m) = mode {
                worker.send(UiCommand::SdrSetRbw(m));
                format!("{{\"ok\":true,\"action\":\"sdr-rbw\",\"rbw_mode\":{m}}}")
            } else {
                "{\"ok\":false,\"error\":\"usage: sdr-rbw <narrow|med|wide|0|1|2>\"}".to_string()
            }
        }
        "sdr-palette" => {
            if let Some(p) = arg.and_then(SdrPalette::from_name) {
                if let Ok(mut st) = state.lock() {
                    st.pending_sdr_actions.push(SdrUiAction::SetPalette(p));
                }
                format!("{{\"ok\":true,\"action\":\"sdr-palette\",\"palette\":{}}}", json_escape(p.label()))
            } else {
                "{\"ok\":false,\"error\":\"usage: sdr-palette <sdrpp|inferno|turbo|plasma|viridis>\"}".to_string()
            }
        }
        "sdr-range" => {
            let rest = trimmed.strip_prefix("sdr-range").unwrap_or("").trim();
            if rest.eq_ignore_ascii_case("auto") {
                if let Ok(mut st) = state.lock() {
                    st.pending_sdr_actions.push(SdrUiAction::AutoRange);
                }
                "{\"ok\":true,\"action\":\"sdr-range\",\"mode\":\"auto\"}".to_string()
            } else {
                let toks: Vec<&str> = rest.split_whitespace().collect();
                if toks.len() >= 2 {
                    if let (Ok(min_db), Ok(max_db)) = (toks[0].parse::<f32>(), toks[1].parse::<f32>()) {
                        if let Ok(mut st) = state.lock() {
                            st.pending_sdr_actions.push(SdrUiAction::SetRange { min_db, max_db });
                        }
                        return format!("{{\"ok\":true,\"action\":\"sdr-range\",\"min_db\":{min_db},\"max_db\":{max_db}}}");
                    }
                }
                "{\"ok\":false,\"error\":\"usage: sdr-range <auto | min_db max_db>\"}".to_string()
            }
        }
        "sdr-baseline" => {
            let act = match arg.unwrap_or("").to_ascii_lowercase().as_str() {
                "capture" => Some(SdrUiAction::CaptureBaseline),
                "on" => Some(SdrUiAction::SetBaselineEnabled(true)),
                "off" => Some(SdrUiAction::SetBaselineEnabled(false)),
                "clear" => Some(SdrUiAction::ClearBaseline),
                _ => None,
            };
            if let Some(a) = act {
                if let Ok(mut st) = state.lock() {
                    st.pending_sdr_actions.push(a);
                }
                format!("{{\"ok\":true,\"action\":\"sdr-baseline\",\"op\":{}}}", json_escape(arg.unwrap_or("")))
            } else {
                "{\"ok\":false,\"error\":\"usage: sdr-baseline <capture|on|off|clear>\"}".to_string()
            }
        }
        "sdr-marker" => {
            let rest = trimmed.strip_prefix("sdr-marker").unwrap_or("").trim();
            if rest.eq_ignore_ascii_case("clear") {
                if let Ok(mut st) = state.lock() {
                    st.pending_sdr_actions.push(SdrUiAction::SetMarkers { m1: None, m2: None });
                }
                "{\"ok\":true,\"action\":\"sdr-marker\",\"cleared\":true}".to_string()
            } else {
                let toks: Vec<&str> = rest.split_whitespace().collect();
                let m1 = toks.first().and_then(|s| s.parse::<f32>().ok());
                let m2 = toks.get(1).and_then(|s| s.parse::<f32>().ok());
                if m1.is_some() {
                    if let Ok(mut st) = state.lock() {
                        st.pending_sdr_actions.push(SdrUiAction::SetMarkers { m1, m2 });
                    }
                    format!("{{\"ok\":true,\"action\":\"sdr-marker\",\"m1\":{:?},\"m2\":{:?}}}", m1, m2)
                } else {
                    "{\"ok\":false,\"error\":\"usage: sdr-marker <clear | m1_mhz [m2_mhz]>\"}".to_string()
                }
            }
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
        "highlight" => {
            let rest = trimmed.strip_prefix("highlight").unwrap_or("").trim();
            let mut it = rest.splitn(2, char::is_whitespace);
            let target = it.next().unwrap_or("").trim();
            let label = it.next().unwrap_or("").trim().to_string();
            if target.is_empty() {
                "{\"ok\":false,\"error\":\"usage: highlight <region_name> [label]\"}".to_string()
            } else {
                if let Ok(mut st) = state.lock() {
                    st.tutor.highlight = Some(HighlightOverlay {
                        target: HighlightTarget::Named(target.to_string()),
                        label: label.clone(),
                        color: [250, 204, 21],
                    });
                }
                format!(
                    "{{\"ok\":true,\"action\":\"highlight\",\"target\":{},\"label\":{}}}",
                    json_escape(target),
                    json_escape(&label)
                )
            }
        }
        "highlight-rect" => {
            let rest = trimmed.strip_prefix("highlight-rect").unwrap_or("").trim();
            let tokens: Vec<&str> = rest.splitn(5, char::is_whitespace).collect();
            if tokens.len() < 4 {
                "{\"ok\":false,\"error\":\"usage: highlight-rect <x> <y> <w> <h> [label] (normalized 0..1)\"}".to_string()
            } else if let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
                tokens[0].parse::<f32>(),
                tokens[1].parse::<f32>(),
                tokens[2].parse::<f32>(),
                tokens[3].parse::<f32>(),
            ) {
                let label = tokens.get(4).copied().unwrap_or("").trim().to_string();
                if let Ok(mut st) = state.lock() {
                    st.tutor.highlight = Some(HighlightOverlay {
                        target: HighlightTarget::NormalizedRect { x, y, w, h },
                        label: label.clone(),
                        color: [56, 189, 248],
                    });
                }
                format!(
                    "{{\"ok\":true,\"action\":\"highlight-rect\",\"rect\":[{x},{y},{w},{h}],\"label\":{}}}",
                    json_escape(&label)
                )
            } else {
                "{\"ok\":false,\"error\":\"invalid float coordinates\"}".to_string()
            }
        }
        "highlight-freq" => {
            let rest = trimmed.strip_prefix("highlight-freq").unwrap_or("").trim();
            let tokens: Vec<&str> = rest.splitn(3, char::is_whitespace).collect();
            if tokens.len() < 2 {
                "{\"ok\":false,\"error\":\"usage: highlight-freq <start_mhz> <end_mhz> [label]\"}".to_string()
            } else if let (Ok(start_mhz), Ok(end_mhz)) =
                (tokens[0].parse::<f32>(), tokens[1].parse::<f32>())
            {
                let label = tokens.get(2).copied().unwrap_or("").trim().to_string();
                if let Ok(mut st) = state.lock() {
                    st.tutor.highlight = Some(HighlightOverlay {
                        target: HighlightTarget::SdrFreqBand { start_mhz, end_mhz },
                        label: label.clone(),
                        color: [192, 132, 252],
                    });
                }
                format!(
                    "{{\"ok\":true,\"action\":\"highlight-freq\",\"band\":[{start_mhz},{end_mhz}],\"label\":{}}}",
                    json_escape(&label)
                )
            } else {
                "{\"ok\":false,\"error\":\"invalid MHz values\"}".to_string()
            }
        }
        "highlight-clear" => {
            if let Ok(mut st) = state.lock() {
                st.tutor.highlight = None;
            }
            "{\"ok\":true,\"action\":\"highlight-clear\"}".to_string()
        }
        "tutor" => {
            // Format: tutor <badge> | <title> | <body>  (or: tutor <title> | <body>)
            let rest = trimmed.strip_prefix("tutor").unwrap_or("").trim();
            let segs: Vec<&str> = rest.split('|').map(|s| s.trim()).collect();
            let (badge, title, body) = match segs.as_slice() {
                [b, t, body, ..] => ((*b).to_string(), (*t).to_string(), (*body).to_string()),
                [t, body] => ("AGENT GUIDE".to_string(), (*t).to_string(), (*body).to_string()),
                [body] if !body.is_empty() => (
                    "AGENT GUIDE".to_string(),
                    "Guided Tip".to_string(),
                    (*body).to_string(),
                ),
                _ => {
                    return "{\"ok\":false,\"error\":\"usage: tutor <badge> | <title> | <body>\"}"
                        .to_string();
                }
            };
            let seq = if let Ok(mut st) = state.lock() {
                st.tutor.show_card(badge.clone(), title.clone(), body.clone());
                st.tutor.next_seq
            } else {
                0
            };
            format!(
                "{{\"ok\":true,\"action\":\"tutor\",\"seq\":{seq},\"badge\":{},\"title\":{}}}",
                json_escape(&badge),
                json_escape(&title)
            )
        }
        "tutor-clear" => {
            if let Ok(mut st) = state.lock() {
                st.tutor.card = None;
                st.tutor.highlight = None;
            }
            "{\"ok\":true,\"action\":\"tutor-clear\"}".to_string()
        }
        "regions" => {
            let st = state.lock().unwrap();
            let names: Vec<String> = st.ui_region_names.iter().map(|s| json_escape(s)).collect();
            format!("{{\"ok\":true,\"regions\":[{}]}}", names.join(","))
        }
        "quit" => {
            worker.send(UiCommand::Disconnect);
            if let Ok(mut q) = quit_flag.lock() {
                *q = true;
            }
            "{\"ok\":true,\"action\":\"quit\"}".to_string()
        }
        "help" => {
            "{\"ok\":true,\"commands\":[\"status\",\"logs [N]\",\"regions\",\"connect [port]\",\"disconnect\",\"enter-sdr\",\"exit-sdr\",\"enter-usb\",\"exit-usb\",\"view <name>\",\"sdr-gain <+|->\",\"sdr-mode\",\"sdr-reset-peaks\",\"sdr-pause\",\"sdr-resume\",\"sdr-tune <start_khz> <step_khz>\",\"sdr-span <80m|40m|ch1|ch6|ch11|ble37|ble38|ble39>\",\"sdr-rbw <narrow|med|wide>\",\"sdr-palette <sdrpp|inferno|turbo|plasma|viridis>\",\"sdr-range <auto|min max>\",\"sdr-baseline <capture|on|off|clear>\",\"sdr-marker <clear|m1 [m2]>\",\"scan-wifi\",\"scan-ble\",\"shell <cmd>\",\"highlight <region> [label]\",\"highlight-rect <x> <y> <w> <h> [label]\",\"highlight-freq <f0> <f1> [label]\",\"highlight-clear\",\"tutor <badge> | <title> | <body>\",\"tutor-clear\",\"quit\"]}".to_string()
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn ctl_sdr_commands_parse_and_queue_actions() {
        let state = Arc::new(Mutex::new(SharedState::default()));
        let (tx, rx) = mpsc::channel();
        let worker = WorkerHandle::from_sender_for_test(state.clone(), tx);
        let quit = Arc::new(Mutex::new(false));

        let r1 = handle_command("sdr-span ch6", &state, &worker, &quit);
        assert!(r1.contains("\"ok\":true") && r1.contains("2427000"), "{r1}");
        assert!(matches!(rx.try_recv(), Ok(UiCommand::SdrTune { start_khz: 2_427_000, step_khz: 125 })));

        let r2 = handle_command("sdr-rbw narrow", &state, &worker, &quit);
        assert!(r2.contains("\"rbw_mode\":0"), "{r2}");
        assert!(matches!(rx.try_recv(), Ok(UiCommand::SdrSetRbw(0))));

        let r3 = handle_command("sdr-palette plasma", &state, &worker, &quit);
        assert!(r3.contains("\"ok\":true"), "{r3}");

        let r4 = handle_command("sdr-marker 2437.0 2448.0", &state, &worker, &quit);
        assert!(r4.contains("\"ok\":true"), "{r4}");

        let r5 = handle_command("sdr-baseline capture", &state, &worker, &quit);
        assert!(r5.contains("\"ok\":true"), "{r5}");

        let r_bad = handle_command("sdr-span bogus", &state, &worker, &quit);
        assert!(r_bad.contains("\"ok\":false"), "{r_bad}");

        let pending = state.lock().unwrap().pending_sdr_actions.len();
        assert_eq!(pending, 3);
    }
}
