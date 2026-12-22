//! Native Rust Pigweed HDLC RPC client for T-Dongle S3 over USB-Serial/JTAG.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use prost::Message;

use crate::hdlc::{encode_ui_frame, HdlcDecoder, HdlcFrame, LOG_ADDRESS, RPC_ADDRESS};
use crate::proto::*;

pub const DEFAULT_BAUD: u32 = 115_200;

/// Returns all candidate serial ports, preferring Espressif USB-Serial/JTAG first.
pub fn list_candidate_ports() -> Vec<String> {
    let mut ports = Vec::new();
    if let Some(auto) = detect_espressif_port() {
        ports.push(auto);
    }
    if let Ok(avail) = serialport::available_ports() {
        for p in avail {
            if !ports.contains(&p.port_name) {
                ports.push(p.port_name);
            }
        }
    }
    ports
}

/// Auto-detects the T-Dongle S3 serial port in either RF Lab mode (Espressif
/// USB-Serial/JTAG) or Composite USB Drive mode (LilyGO CDC-ACM).
pub fn detect_espressif_port() -> Option<String> {
    if let Ok(entries) = std::fs::read_dir("/dev/serial/by-id") {
        let mut matches: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.contains("Espressif_USB_JTAG") || s.contains("LilyGO_T-Dongle"))
                    .unwrap_or(false)
            })
            .collect();
        matches.sort();
        if let Some(first) = matches.first() {
            if let Ok(resolved) = std::fs::canonicalize(first) {
                return Some(resolved.to_string_lossy().into_owned());
            }
            return Some(first.to_string_lossy().into_owned());
        }
    }
    if let Ok(avail) = serialport::available_ports() {
        let mut fallback: Option<String> = None;
        for p in avail {
            if let serialport::SerialPortType::UsbPort(info) = p.port_type {
                // 0x303A = Espressif USB-Serial/JTAG; 0x2FE3 = Zephyr USB (USB Drive Mode)
                if info.vid == 0x303A || info.vid == 0x2FE3 {
                    // On macOS, prefer /dev/cu.* (callout) over /dev/tty.* (which blocks on DCD).
                    if p.port_name.starts_with("/dev/tty.") {
                        if fallback.is_none() {
                            fallback = Some(p.port_name);
                        }
                    } else {
                        return Some(p.port_name);
                    }
                }
            }
        }
        if fallback.is_some() {
            return fallback;
        }
    }
    None
}

pub struct RpcClient {
    port_name: String,
    port: Box<dyn serialport::SerialPort>,
    decoder: HdlcDecoder,
    next_call_id: u32,
    pending_logs: VecDeque<String>,
}

impl RpcClient {
    pub fn open(port_name: &str, baud: u32) -> Result<Self, String> {
        let port = serialport::new(port_name, baud)
            .timeout(Duration::from_millis(25))
            .open()
            .map_err(|e| format!("Failed to open {port_name}: {e}"))?;
        let _ = port.clear(serialport::ClearBuffer::Input);
        Ok(Self {
            port_name: port_name.to_string(),
            port,
            decoder: HdlcDecoder::new(),
            next_call_id: 1,
            pending_logs: VecDeque::new(),
        })
    }

    pub fn port_name(&self) -> &str {
        &self.port_name
    }

    pub fn drain_logs(&mut self, out: &mut Vec<String>) {
        // Non-blocking poll for any spontaneous log frames.
        let mut tmp = [0u8; 512];
        if let Ok(n) = self.port.read(&mut tmp) {
            if n > 0 {
                let mut frames = Vec::new();
                self.decoder.push(&tmp[..n], &mut frames);
                for f in frames {
                    if f.address == LOG_ADDRESS {
                        self.push_log_bytes(&f.data);
                    }
                }
            }
        }
        while let Some(line) = self.pending_logs.pop_front() {
            out.push(line);
        }
    }

    fn push_log_bytes(&mut self, data: &[u8]) {
        let text = String::from_utf8_lossy(data);
        for line in text.lines() {
            let trimmed = line.trim_end();
            if !trimmed.is_empty() {
                self.pending_logs.push_back(trimmed.to_string());
                if self.pending_logs.len() > 500 {
                    self.pending_logs.pop_front();
                }
            }
        }
    }

    fn alloc_call_id(&mut self) -> u32 {
        let id = self.next_call_id;
        self.next_call_id = self.next_call_id.wrapping_add(1).max(1);
        id
    }

    fn send_request<Req: Message>(
        &mut self,
        service_id: u32,
        method_id: u32,
        req: &Req,
    ) -> Result<u32, String> {
        let call_id = self.alloc_call_id();
        let pkt = RpcPacket {
            r#type: packet_type::REQUEST,
            channel_id: CHANNEL_ID,
            service_id,
            method_id,
            payload: req.encode_to_vec(),
            status: 0,
            call_id,
        };
        let frame = encode_ui_frame(RPC_ADDRESS, &pkt.encode_to_vec());
        self.port
            .write_all(&frame)
            .and_then(|_| self.port.flush())
            .map_err(|e| format!("Serial write failed: {e}"))?;
        Ok(call_id)
    }

    fn read_frames(&mut self, out: &mut Vec<HdlcFrame>) -> Result<(), String> {
        let mut buf = [0u8; 1024];
        match self.port.read(&mut buf) {
            Ok(n) if n > 0 => {
                self.decoder.push(&buf[..n], out);
                Ok(())
            }
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(()),
            Err(e) => Err(format!("Serial read error: {e}")),
        }
    }

    fn unary_call<Req: Message, Resp: Message + Default>(
        &mut self,
        service_id: u32,
        method_id: u32,
        req: &Req,
        timeout: Duration,
    ) -> Result<Resp, String> {
        let call_id = self.send_request(service_id, method_id, req)?;
        let deadline = Instant::now() + timeout;
        let mut frames = Vec::new();

        while Instant::now() < deadline {
            frames.clear();
            self.read_frames(&mut frames)?;
            for f in frames.drain(..) {
                if f.address == LOG_ADDRESS {
                    self.push_log_bytes(&f.data);
                    continue;
                }
                if f.address != RPC_ADDRESS {
                    continue;
                }
                let Ok(pkt) = RpcPacket::decode(f.data.as_slice()) else {
                    continue;
                };
                if pkt.service_id != service_id || pkt.method_id != method_id {
                    continue;
                }
                if pkt.call_id != 0 && pkt.call_id != call_id {
                    continue;
                }
                match pkt.r#type {
                    packet_type::RESPONSE => {
                        if pkt.status != 0 {
                            return Err(format!(
                                "RPC returned {} ({})",
                                pw_status_name(pkt.status),
                                pkt.status
                            ));
                        }
                        return Resp::decode(pkt.payload.as_slice())
                            .map_err(|e| format!("Protobuf decode failed: {e}"));
                    }
                    packet_type::SERVER_ERROR => {
                        return Err(format!(
                            "RPC server error: {} ({})",
                            pw_status_name(pkt.status),
                            pkt.status
                        ));
                    }
                    _ => {}
                }
            }
        }
        Err("RPC timed out".to_string())
    }

    fn server_stream_call<Req: Message, Item: Message + Default>(
        &mut self,
        service_id: u32,
        method_id: u32,
        req: &Req,
        timeout: Duration,
    ) -> Result<(u32, Vec<Item>), String> {
        let call_id = self.send_request(service_id, method_id, req)?;
        let deadline = Instant::now() + timeout;
        let mut frames = Vec::new();
        let mut items = Vec::new();

        while Instant::now() < deadline {
            frames.clear();
            self.read_frames(&mut frames)?;
            for f in frames.drain(..) {
                if f.address == LOG_ADDRESS {
                    self.push_log_bytes(&f.data);
                    continue;
                }
                if f.address != RPC_ADDRESS {
                    continue;
                }
                let Ok(pkt) = RpcPacket::decode(f.data.as_slice()) else {
                    continue;
                };
                if pkt.service_id != service_id || pkt.method_id != method_id {
                    continue;
                }
                if pkt.call_id != 0 && pkt.call_id != call_id {
                    continue;
                }
                match pkt.r#type {
                    packet_type::SERVER_STREAM => {
                        let item = Item::decode(pkt.payload.as_slice())
                            .map_err(|e| format!("Stream item decode failed: {e}"))?;
                        items.push(item);
                    }
                    packet_type::RESPONSE => {
                        return Ok((pkt.status, items));
                    }
                    packet_type::SERVER_ERROR => {
                        return Err(format!(
                            "RPC stream error: {} ({})",
                            pw_status_name(pkt.status),
                            pkt.status
                        ));
                    }
                    _ => {}
                }
            }
        }
        Err("Streaming RPC timed out".to_string())
    }

    // -----------------------------------------------------------------------
    // High-level tdongle.Dongle & tdongle.Radio methods
    // -----------------------------------------------------------------------

    pub fn get_status(&mut self) -> Result<StatusResponse, String> {
        self.unary_call(
            SVC_DONGLE,
            methods::GET_STATUS,
            &Empty {},
            Duration::from_secs(2),
        )
    }

    pub fn set_view(&mut self, view: DisplayView) -> Result<(), String> {
        let _: Empty = self.unary_call(
            SVC_DONGLE,
            methods::SET_VIEW,
            &SetViewRequest { view: view as i32 },
            Duration::from_secs(2),
        )?;
        Ok(())
    }

    pub fn set_pet(&mut self, species: PetSpecies, boop: bool) -> Result<(), String> {
        let _: Empty = self.unary_call(
            SVC_DONGLE,
            methods::SET_PET,
            &SetPetRequest {
                species: species as i32,
                boop,
            },
            Duration::from_secs(2),
        )?;
        Ok(())
    }

    pub fn set_led(&mut self, override_enabled: bool, r: u8, g: u8, b: u8) -> Result<(), String> {
        let _: Empty = self.unary_call(
            SVC_DONGLE,
            methods::SET_LED,
            &SetLedRequest {
                override_enabled,
                r: r as u32,
                g: g as u32,
                b: b as u32,
            },
            Duration::from_secs(2),
        )?;
        Ok(())
    }

    pub fn display_message(&mut self, text: &str) -> Result<(), String> {
        let _: Empty = self.unary_call(
            SVC_DONGLE,
            methods::DISPLAY_MESSAGE,
            &DisplayMessageRequest {
                text: text.to_string(),
            },
            Duration::from_secs(2),
        )?;
        Ok(())
    }

    pub fn exec_shell(&mut self, command: &str) -> Result<ExecShellResponse, String> {
        self.unary_call(
            SVC_DONGLE,
            methods::EXEC_SHELL,
            &ExecShellRequest {
                command: command.to_string(),
            },
            Duration::from_secs(6),
        )
    }

    pub fn reboot_to_bootloader(&mut self) -> Result<(), String> {
        let _: Empty = self.unary_call(
            SVC_DONGLE,
            methods::REBOOT_TO_BOOTLOADER,
            &Empty {},
            Duration::from_secs(2),
        )?;
        Ok(())
    }

    /// Captures the live 160x80 RGB565 framebuffer and decodes to RGBA8888.
    pub fn capture_screen_rgba(&mut self) -> Result<(usize, usize, Vec<u8>), String> {
        let (status, chunks): (u32, Vec<ScreenChunk>) = self.server_stream_call(
            SVC_DONGLE,
            methods::CAPTURE_SCREEN,
            &Empty {},
            Duration::from_secs(5),
        )?;
        if status != 0 {
            return Err(format!("CaptureScreen failed: {}", pw_status_name(status)));
        }
        let first = chunks
            .first()
            .ok_or_else(|| "CaptureScreen returned no chunks".to_string())?;
        let w = first.width as usize;
        let h = first.height as usize;
        let mut rgba = vec![0u8; w * h * 4];
        for chunk in chunks {
            let y0 = chunk.y_offset as usize;
            let raw = &chunk.rgb565_be;
            let n_px = raw.len() / 2;
            for i in 0..n_px {
                let idx = y0 * w + i;
                if idx >= w * h {
                    break;
                }
                let px = u16::from_be_bytes([raw[2 * i], raw[2 * i + 1]]);
                let r = (((px >> 11) & 0x1F) * 255 / 31) as u8;
                let g = (((px >> 5) & 0x3F) * 255 / 63) as u8;
                let b = ((px & 0x1F) * 255 / 31) as u8;
                let o = idx * 4;
                rgba[o] = r;
                rgba[o + 1] = g;
                rgba[o + 2] = b;
                rgba[o + 3] = 255;
            }
        }
        Ok((w, h, rgba))
    }

    pub fn scan_wifi(&mut self) -> Result<Vec<ApInfo>, String> {
        let (status, aps) = self.server_stream_call(
            SVC_RADIO,
            methods::SCAN_WIFI,
            &Empty {},
            Duration::from_secs(12),
        )?;
        if status != 0 {
            return Err(format!("ScanWifi failed: {}", pw_status_name(status)));
        }
        Ok(aps)
    }

    pub fn get_channel_report(&mut self) -> Result<ChannelReport, String> {
        self.unary_call(
            SVC_RADIO,
            methods::GET_CHANNEL_REPORT,
            &Empty {},
            Duration::from_secs(12),
        )
    }

    pub fn get_link_quality(&mut self) -> Result<LinkQuality, String> {
        self.unary_call(
            SVC_RADIO,
            methods::GET_LINK_QUALITY,
            &Empty {},
            Duration::from_secs(4),
        )
    }

    pub fn scan_lan(&mut self) -> Result<Vec<LanHost>, String> {
        let (status, hosts) = self.server_stream_call(
            SVC_RADIO,
            methods::SCAN_LAN,
            &Empty {},
            Duration::from_secs(15),
        )?;
        if status != 0 {
            return Err(format!("ScanLan failed: {}", pw_status_name(status)));
        }
        Ok(hosts)
    }

    pub fn scan_ble(&mut self) -> Result<Vec<BleDevice>, String> {
        let (status, devs) = self.server_stream_call(
            SVC_RADIO,
            methods::SCAN_BLE,
            &Empty {},
            Duration::from_secs(10),
        )?;
        if status != 0 {
            return Err(format!("ScanBle failed: {}", pw_status_name(status)));
        }
        Ok(devs)
    }

    pub fn set_distance_config(
        &mut self,
        target_kind: DistanceTargetKind,
        target: &str,
        env: DistanceEnv,
        tx_power_1m_dbm: i32,
    ) -> Result<(), String> {
        let _: Empty = self.unary_call(
            SVC_RADIO,
            methods::SET_DISTANCE_CONFIG,
            &DistanceConfigRequest {
                target_kind: target_kind as i32,
                target: target.to_string(),
                env: env as i32,
                tx_power_1m_dbm,
            },
            Duration::from_secs(2),
        )?;
        Ok(())
    }

    pub fn get_distance_estimate(&mut self) -> Result<DistanceEstimate, String> {
        self.unary_call(
            SVC_RADIO,
            methods::GET_DISTANCE_ESTIMATE,
            &Empty {},
            Duration::from_secs(2),
        )
    }

    // tdongle.Storage (microSD + switchable USB Flash Drive Mode)
    pub fn get_storage_info(&mut self) -> Result<StorageInfo, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_GET_INFO,
            &Empty {},
            Duration::from_secs(3),
        )
    }

    pub fn sd_set_logging(&mut self, enabled: bool, interval_s: u32) -> Result<StorageInfo, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_SET_LOGGING,
            &SetLoggingRequest {
                enabled,
                interval_s,
            },
            Duration::from_secs(3),
        )
    }

    pub fn sd_log_snapshot_now(&mut self) -> Result<StorageInfo, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_LOG_SNAPSHOT_NOW,
            &Empty {},
            Duration::from_secs(4),
        )
    }

    pub fn sd_save_screenshot(&mut self) -> Result<ScreenshotResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_SAVE_SCREENSHOT,
            &Empty {},
            Duration::from_secs(5),
        )
    }

    pub fn sd_save_config(&mut self) -> Result<SdActionResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_SAVE_CONFIG,
            &Empty {},
            Duration::from_secs(3),
        )
    }

    pub fn sd_write_file(&mut self, rel_path: &str, data: &[u8]) -> Result<SdActionResponse, String> {
        const CHUNK: usize = 256;
        let mut offset: usize = 0;
        loop {
            let end = (offset + CHUNK).min(data.len());
            let slice = &data[offset..end];
            let last: SdActionResponse = self.unary_call(
                SVC_STORAGE,
                methods::STORAGE_WRITE_FILE_CHUNK,
                &SdWriteChunkRequest {
                    path: rel_path.to_string(),
                    offset: offset as u32,
                    data: slice.to_vec(),
                },
                Duration::from_secs(5),
            )?;
            if !last.ok || slice.len() < CHUNK {
                return Ok(last);
            }
            offset = end;
            if offset == data.len() {
                return self.unary_call(
                    SVC_STORAGE,
                    methods::STORAGE_WRITE_FILE_CHUNK,
                    &SdWriteChunkRequest {
                        path: rel_path.to_string(),
                        offset: offset as u32,
                        data: Vec::new(),
                    },
                    Duration::from_secs(5),
                );
            }
        }
    }

    pub fn sd_delete_file(&mut self, rel_path: &str) -> Result<SdActionResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_DELETE_FILE,
            &SdPathRequest {
                path: rel_path.to_string(),
            },
            Duration::from_secs(3),
        )
    }

    pub fn enter_usb_drive_mode(&mut self) -> Result<SdActionResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_ENTER_USB_DRIVE_MODE,
            &Empty {},
            Duration::from_secs(3),
        )
    }

    pub fn exit_usb_drive_mode(&mut self) -> Result<SdActionResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_EXIT_USB_DRIVE_MODE,
            &Empty {},
            Duration::from_secs(3),
        )
    }

    // MCUboot A/B firmware updates (SD drop-in + Pigweed RPC streaming)
    pub fn get_ota_info(&mut self) -> Result<OtaInfo, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_GET_OTA_INFO,
            &Empty {},
            Duration::from_secs(3),
        )
    }

    pub fn apply_sd_update(&mut self, rel_path: &str) -> Result<OtaResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_APPLY_SD_UPDATE,
            &SdPathRequest {
                path: rel_path.to_string(),
            },
            Duration::from_secs(60),
        )
    }

    pub fn ota_begin(&mut self, total_bytes: u32) -> Result<OtaResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_OTA_BEGIN,
            &OtaBeginRequest { total_bytes },
            Duration::from_secs(4),
        )
    }

    pub fn ota_write_chunk(&mut self, offset: u32, data: &[u8]) -> Result<OtaResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_OTA_WRITE_CHUNK,
            &OtaChunkRequest {
                offset,
                data: data.to_vec(),
            },
            Duration::from_secs(4),
        )
    }

    pub fn ota_finish(&mut self, reboot: bool) -> Result<OtaResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_OTA_FINISH,
            &OtaFinishRequest { reboot },
            Duration::from_secs(6),
        )
    }

    pub fn ota_abort(&mut self) -> Result<OtaResponse, String> {
        self.unary_call(
            SVC_STORAGE,
            methods::STORAGE_OTA_ABORT,
            &Empty {},
            Duration::from_secs(3),
        )
    }
}
