//! Prost wire definitions matching `app/proto/dongle.proto` and
//! Pigweed's `pw.rpc.internal.RpcPacket`, plus `pw_rpc` ID hashing.

#![allow(dead_code)]

use prost::Message;

/// Pigweed `pw_rpc` / `pw_tokenizer` 32-bit string hash (`HASH_CONSTANT = 65599`).
pub const fn hash_65599(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut hash: u32 = bytes.len() as u32;
    let mut coeff: u32 = 65599;
    let mut i = 0;
    while i < bytes.len() {
        hash = hash.wrapping_add(coeff.wrapping_mul(bytes[i] as u32));
        coeff = coeff.wrapping_mul(65599);
        i += 1;
    }
    hash
}

pub const CHANNEL_ID: u32 = 1;
pub const SVC_DONGLE: u32 = hash_65599("tdongle.Dongle");
pub const SVC_RADIO: u32 = hash_65599("tdongle.Radio");
pub const SVC_STORAGE: u32 = hash_65599("tdongle.Storage");

pub mod methods {
    use super::hash_65599;

    // tdongle.Dongle
    pub const GET_STATUS: u32 = hash_65599("GetStatus");
    pub const SET_LED: u32 = hash_65599("SetLed");
    pub const DISPLAY_MESSAGE: u32 = hash_65599("DisplayMessage");
    pub const SET_VIEW: u32 = hash_65599("SetView");
    pub const SET_PET: u32 = hash_65599("SetPet");
    pub const EXEC_SHELL: u32 = hash_65599("ExecShell");
    pub const SET_CONSOLE_MODE: u32 = hash_65599("SetConsoleMode");
    pub const CAPTURE_SCREEN: u32 = hash_65599("CaptureScreen");
    pub const REBOOT_TO_BOOTLOADER: u32 = hash_65599("RebootToBootloader");

    // tdongle.Radio
    pub const SCAN_WIFI: u32 = hash_65599("ScanWifi");
    pub const GET_CHANNEL_REPORT: u32 = hash_65599("GetChannelReport");
    pub const GET_LINK_QUALITY: u32 = hash_65599("GetLinkQuality");
    pub const SCAN_LAN: u32 = hash_65599("ScanLan");
    pub const SCAN_BLE: u32 = hash_65599("ScanBle");
    pub const SET_DISTANCE_CONFIG: u32 = hash_65599("SetDistanceConfig");
    pub const GET_DISTANCE_ESTIMATE: u32 = hash_65599("GetDistanceEstimate");

    // tdongle.Storage
    pub const STORAGE_GET_INFO: u32 = hash_65599("GetInfo");
    pub const STORAGE_MOUNT: u32 = hash_65599("Mount");
    pub const STORAGE_UNMOUNT: u32 = hash_65599("Unmount");
    pub const STORAGE_SET_LOGGING: u32 = hash_65599("SetLogging");
    pub const STORAGE_LOG_SNAPSHOT_NOW: u32 = hash_65599("LogSnapshotNow");
    pub const STORAGE_SAVE_SCREENSHOT: u32 = hash_65599("SaveScreenshot");
    pub const STORAGE_SAVE_CONFIG: u32 = hash_65599("SaveConfig");
    pub const STORAGE_LOAD_CONFIG: u32 = hash_65599("LoadConfig");
    pub const STORAGE_WRITE_FILE_CHUNK: u32 = hash_65599("WriteFileChunk");
    pub const STORAGE_DELETE_FILE: u32 = hash_65599("DeleteFile");
    pub const STORAGE_ENTER_USB_DRIVE_MODE: u32 = hash_65599("EnterUsbDriveMode");
    pub const STORAGE_EXIT_USB_DRIVE_MODE: u32 = hash_65599("ExitUsbDriveMode");
    pub const STORAGE_GET_OTA_INFO: u32 = hash_65599("GetOtaInfo");
    pub const STORAGE_APPLY_SD_UPDATE: u32 = hash_65599("ApplySdUpdate");
    pub const STORAGE_OTA_BEGIN: u32 = hash_65599("OtaBegin");
    pub const STORAGE_OTA_WRITE_CHUNK: u32 = hash_65599("OtaWriteChunk");
    pub const STORAGE_OTA_FINISH: u32 = hash_65599("OtaFinish");
    pub const STORAGE_OTA_ABORT: u32 = hash_65599("OtaAbort");
}

// ---------------------------------------------------------------------------
// pw.rpc.internal.RpcPacket
// ---------------------------------------------------------------------------

pub mod packet_type {
    pub const REQUEST: i32 = 0;
    pub const RESPONSE: i32 = 1;
    pub const CLIENT_STREAM: i32 = 2;
    pub const CLIENT_ERROR: i32 = 4;
    pub const SERVER_ERROR: i32 = 5;
    pub const SERVER_STREAM: i32 = 7;
    pub const CLIENT_REQUEST_COMPLETION: i32 = 8;
}

#[derive(Clone, PartialEq, Message)]
pub struct RpcPacket {
    #[prost(int32, tag = "1")]
    pub r#type: i32,
    #[prost(uint32, tag = "2")]
    pub channel_id: u32,
    #[prost(fixed32, tag = "3")]
    pub service_id: u32,
    #[prost(fixed32, tag = "4")]
    pub method_id: u32,
    #[prost(bytes = "vec", tag = "5")]
    pub payload: Vec<u8>,
    #[prost(uint32, tag = "6")]
    pub status: u32,
    #[prost(uint32, tag = "7")]
    pub call_id: u32,
}

// ---------------------------------------------------------------------------
// tdongle enums & messages
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum DisplayView {
    Overview = 0,
    Channels = 1,
    Aps = 2,
    Link = 3,
    Pet = 4,
    Ble = 5,
    Waterfall = 6,
    Distance = 7,
    HuntWifi = 8,
    HuntBle = 9,
}

impl DisplayView {
    pub const ALL_ORDERED: [DisplayView; 8] = [
        DisplayView::Pet,
        DisplayView::Overview,
        DisplayView::Channels,
        DisplayView::Waterfall,
        DisplayView::Aps,
        DisplayView::Link,
        DisplayView::Distance,
        DisplayView::Ble,
    ];

    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::Overview,
            1 => Self::Channels,
            2 => Self::Aps,
            3 => Self::Link,
            4 => Self::Pet,
            5 => Self::Ble,
            6 => Self::Waterfall,
            7 => Self::Distance,
            8 => Self::HuntWifi,
            9 => Self::HuntBle,
            _ => Self::Pet,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pet => "Pet",
            Self::Overview => "Overview",
            Self::Channels => "Channels",
            Self::Waterfall => "Waterfall",
            Self::Aps => "Wi-Fi APs",
            Self::Link => "Link & LAN",
            Self::Distance => "Distance Radar",
            Self::Ble => "BLE 5",
            Self::HuntWifi => "Hunt Wi-Fi",
            Self::HuntBle => "Hunt BLE",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum PetSpecies {
    Kitten = 0,
    Puppy = 1,
}

impl PetSpecies {
    pub fn from_i32(v: i32) -> Self {
        if v == 1 {
            Self::Puppy
        } else {
            Self::Kitten
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum DistanceTargetKind {
    Auto = 0,
    Wifi = 1,
    Ble = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum DistanceEnv {
    Indoor = 0,
    Open = 1,
    Dense = 2,
}

#[derive(Clone, PartialEq, Message)]
pub struct Empty {}

#[derive(Clone, PartialEq, Message)]
pub struct StatusResponse {
    #[prost(uint64, tag = "1")]
    pub uptime_ms: u64,
    #[prost(uint32, tag = "2")]
    pub boot_presses: u32,
    #[prost(string, tag = "3")]
    pub ipv4: String,
    #[prost(bool, tag = "4")]
    pub led_override: bool,
    #[prost(uint32, tag = "5")]
    pub led_r: u32,
    #[prost(uint32, tag = "6")]
    pub led_g: u32,
    #[prost(uint32, tag = "7")]
    pub led_b: u32,
    #[prost(string, tag = "8")]
    pub display_message: String,
    #[prost(int32, tag = "9")]
    pub active_view: i32,
    #[prost(int32, tag = "10")]
    pub pet_species: i32,
    #[prost(string, tag = "11")]
    pub pet_mood: String,
    #[prost(bool, tag = "12")]
    pub sd_mounted: bool,
    #[prost(bool, tag = "13")]
    pub sd_logging: bool,
    #[prost(bool, tag = "14")]
    pub usb_drive_mode: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct StorageInfo {
    #[prost(bool, tag = "1")]
    pub mounted: bool,
    #[prost(uint32, tag = "2")]
    pub total_mb: u32,
    #[prost(uint32, tag = "3")]
    pub free_mb: u32,
    #[prost(bool, tag = "4")]
    pub logging_enabled: bool,
    #[prost(uint32, tag = "5")]
    pub log_interval_s: u32,
    #[prost(string, tag = "6")]
    pub active_log_file: String,
    #[prost(uint32, tag = "7")]
    pub log_entries: u32,
    #[prost(uint32, tag = "8")]
    pub screenshots_saved: u32,
    #[prost(string, tag = "9")]
    pub last_error: String,
    #[prost(bool, tag = "10")]
    pub usb_drive_mode: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct SetLoggingRequest {
    #[prost(bool, tag = "1")]
    pub enabled: bool,
    #[prost(uint32, tag = "2")]
    pub interval_s: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ScreenshotResponse {
    #[prost(bool, tag = "1")]
    pub ok: bool,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(uint32, tag = "3")]
    pub size_bytes: u32,
    #[prost(string, tag = "4")]
    pub error: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct SdActionResponse {
    #[prost(bool, tag = "1")]
    pub ok: bool,
    #[prost(string, tag = "2")]
    pub message: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct SdPathRequest {
    #[prost(string, tag = "1")]
    pub path: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct OtaInfo {
    #[prost(bool, tag = "1")]
    pub mcuboot_enabled: bool,
    #[prost(bool, tag = "2")]
    pub confirmed: bool,
    #[prost(uint32, tag = "3")]
    pub slot1_max_bytes: u32,
    #[prost(bool, tag = "4")]
    pub in_progress: bool,
    #[prost(uint32, tag = "5")]
    pub bytes_written: u32,
    #[prost(uint32, tag = "6")]
    pub total_bytes: u32,
    #[prost(string, tag = "7")]
    pub fw_version: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct OtaBeginRequest {
    #[prost(uint32, tag = "1")]
    pub total_bytes: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct OtaChunkRequest {
    #[prost(uint32, tag = "1")]
    pub offset: u32,
    #[prost(bytes = "vec", tag = "2")]
    pub data: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
pub struct OtaFinishRequest {
    #[prost(bool, tag = "1")]
    pub reboot: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct OtaResponse {
    #[prost(bool, tag = "1")]
    pub ok: bool,
    #[prost(uint32, tag = "2")]
    pub bytes_written: u32,
    #[prost(string, tag = "3")]
    pub message: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct SetPetRequest {
    #[prost(int32, tag = "1")]
    pub species: i32,
    #[prost(bool, tag = "2")]
    pub boop: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct SetLedRequest {
    #[prost(bool, tag = "1")]
    pub override_enabled: bool,
    #[prost(uint32, tag = "2")]
    pub r: u32,
    #[prost(uint32, tag = "3")]
    pub g: u32,
    #[prost(uint32, tag = "4")]
    pub b: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct DisplayMessageRequest {
    #[prost(string, tag = "1")]
    pub text: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct SetViewRequest {
    #[prost(int32, tag = "1")]
    pub view: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ExecShellRequest {
    #[prost(string, tag = "1")]
    pub command: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct ExecShellResponse {
    #[prost(int32, tag = "1")]
    pub exit_code: i32,
    #[prost(string, tag = "2")]
    pub output: String,
    #[prost(bool, tag = "3")]
    pub truncated: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct SetConsoleModeRequest {
    #[prost(int32, tag = "1")]
    pub mode: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ScreenChunk {
    #[prost(uint32, tag = "1")]
    pub width: u32,
    #[prost(uint32, tag = "2")]
    pub height: u32,
    #[prost(uint32, tag = "3")]
    pub y_offset: u32,
    #[prost(uint32, tag = "4")]
    pub rows: u32,
    #[prost(bytes = "vec", tag = "5")]
    pub rgb565_be: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
pub struct ApInfo {
    #[prost(string, tag = "1")]
    pub ssid: String,
    #[prost(string, tag = "2")]
    pub bssid: String,
    #[prost(uint32, tag = "3")]
    pub channel: u32,
    #[prost(int32, tag = "4")]
    pub rssi: i32,
    #[prost(string, tag = "5")]
    pub security: String,
    #[prost(string, tag = "6")]
    pub mfp: String,
    #[prost(bool, tag = "7")]
    pub hidden: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct ChannelStats {
    #[prost(uint32, tag = "1")]
    pub channel: u32,
    #[prost(uint32, tag = "2")]
    pub ap_count: u32,
    #[prost(uint32, tag = "3")]
    pub overlapping_aps: u32,
    #[prost(int32, tag = "4")]
    pub max_rssi: i32,
    #[prost(uint32, tag = "5")]
    pub overlap_score: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ChannelReport {
    #[prost(message, repeated, tag = "1")]
    pub channels: Vec<ChannelStats>,
    #[prost(uint32, tag = "2")]
    pub best_channel: u32,
    #[prost(uint32, tag = "3")]
    pub total_aps: u32,
    #[prost(uint32, tag = "4")]
    pub non_standard_aps: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct LinkQuality {
    #[prost(bool, tag = "1")]
    pub connected: bool,
    #[prost(string, tag = "2")]
    pub ssid: String,
    #[prost(string, tag = "3")]
    pub bssid: String,
    #[prost(uint32, tag = "4")]
    pub channel: u32,
    #[prost(int32, tag = "5")]
    pub rssi: i32,
    #[prost(string, tag = "6")]
    pub link_mode: String,
    #[prost(string, tag = "7")]
    pub security: String,
    #[prost(string, tag = "8")]
    pub ipv4: String,
    #[prost(string, tag = "9")]
    pub netmask: String,
    #[prost(string, tag = "10")]
    pub gateway: String,
    #[prost(int32, tag = "11")]
    pub gateway_rtt_ms: i32,
    #[prost(uint32, tag = "12")]
    pub lan_hosts_known: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct LanHost {
    #[prost(string, tag = "1")]
    pub ip: String,
    #[prost(string, tag = "2")]
    pub mac: String,
    #[prost(bool, tag = "3")]
    pub is_gateway: bool,
    #[prost(bool, tag = "4")]
    pub icmp_reply: bool,
    #[prost(int32, tag = "5")]
    pub rtt_ms: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct BleDevice {
    #[prost(string, tag = "1")]
    pub addr: String,
    #[prost(string, tag = "2")]
    pub addr_type: String,
    #[prost(string, tag = "3")]
    pub name: String,
    #[prost(string, tag = "4")]
    pub vendor: String,
    #[prost(uint32, tag = "5")]
    pub company_id: u32,
    #[prost(uint32, tag = "6")]
    pub service_uuid16: u32,
    #[prost(int32, tag = "7")]
    pub rssi: i32,
    #[prost(uint32, tag = "8")]
    pub packets: u32,
    #[prost(bool, tag = "9")]
    pub connectable: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct DistanceConfigRequest {
    #[prost(int32, tag = "1")]
    pub target_kind: i32,
    #[prost(string, tag = "2")]
    pub target: String,
    #[prost(int32, tag = "3")]
    pub env: i32,
    #[prost(int32, tag = "4")]
    pub tx_power_1m_dbm: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct DistanceEstimate {
    #[prost(bool, tag = "1")]
    pub valid: bool,
    #[prost(bool, tag = "2")]
    pub is_ble: bool,
    #[prost(string, tag = "3")]
    pub target_label: String,
    #[prost(string, tag = "4")]
    pub target_addr: String,
    #[prost(int32, tag = "5")]
    pub rssi_raw: i32,
    #[prost(int32, tag = "6")]
    pub rssi_ema_x10: i32,
    #[prost(uint32, tag = "7")]
    pub distance_cm: u32,
    #[prost(uint32, tag = "8")]
    pub min_distance_cm: u32,
    #[prost(uint32, tag = "9")]
    pub max_distance_cm: u32,
    #[prost(int32, tag = "10")]
    pub tx_power_1m_dbm: i32,
    #[prost(uint32, tag = "11")]
    pub path_loss_n_x10: u32,
    #[prost(string, tag = "12")]
    pub env: String,
    #[prost(string, tag = "13")]
    pub zone: String,
    #[prost(string, tag = "14")]
    pub trend: String,
    #[prost(uint32, tag = "15")]
    pub samples: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct SdWriteChunkRequest {
    #[prost(string, tag = "1")]
    pub path: String,
    #[prost(uint32, tag = "2")]
    pub offset: u32,
    #[prost(bytes = "vec", tag = "3")]
    pub data: Vec<u8>,
}

pub fn pw_status_name(code: u32) -> &'static str {
    match code {
        0 => "OK",
        1 => "CANCELLED",
        2 => "UNKNOWN",
        3 => "INVALID_ARGUMENT",
        4 => "DEADLINE_EXCEEDED",
        5 => "NOT_FOUND",
        6 => "ALREADY_EXISTS",
        7 => "PERMISSION_DENIED",
        8 => "RESOURCE_EXHAUSTED",
        9 => "FAILED_PRECONDITION",
        10 => "ABORTED",
        11 => "OUT_OF_RANGE",
        12 => "UNIMPLEMENTED",
        13 => "INTERNAL",
        14 => "UNAVAILABLE",
        15 => "DATA_LOSS",
        16 => "UNAUTHENTICATED",
        _ => "ERROR",
    }
}
