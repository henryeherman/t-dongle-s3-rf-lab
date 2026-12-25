#define PW_LOG_MODULE_NAME "rpc"

#include "rpc_server.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <cstring>

#include <soc/rtc_cntl_reg.h>
#include <soc/soc.h>
#include <zephyr/device.h>
#include <zephyr/drivers/uart.h>
#include <zephyr/kernel.h>
#include <zephyr/logging/log_backend.h>
#include <zephyr/logging/log_backend_std.h>
#include <zephyr/logging/log_output.h>
#include <zephyr/shell/shell.h>
#include <zephyr/shell/shell_dummy.h>
#include <zephyr/sys/reboot.h>
#include <zephyr/sys/ring_buffer.h>

#include "pw_hdlc/decoder.h"
#include "pw_hdlc/default_addresses.h"
#include "pw_hdlc/encoded_size.h"
#include "pw_hdlc/encoder.h"
#include "pw_hdlc/rpc_channel.h"
#include "pw_log/log.h"
#include "pw_rpc/channel.h"
#include "pw_rpc/server.h"
#include "ble_scanner.h"
#include "distance_estimator.h"
#include "ota_updater.h"
#include "pw_span/span.h"
#include "pw_stream/stream.h"
#include "sd_storage.h"
#include "shell_mux.h"
#include "tdongle/dongle.rpc.pb.h"
#include "usb_drive.h"
#include "wifi_analyzer.h"

namespace {

// Transport UART: USB-Serial/JTAG in normal RF Lab mode, or USB CDC-ACM
// (cdc_acm_uart0) when running in Composite USB Drive Mode.
const device* g_rpc_uart = DEVICE_DT_GET(DT_CHOSEN(zephyr_console));

K_MUTEX_DEFINE(g_tx_mutex);
volatile bool g_in_panic = false;

void WriteUartBulk(const uint8_t* data, size_t len) {
  if (g_rpc_uart == nullptr || !device_is_ready(g_rpc_uart) || data == nullptr ||
      len == 0) {
    return;
  }
  size_t off = 0;
  int64_t deadline = k_uptime_get() + 50;
  while (off < len) {
    int wrote = uart_fifo_fill(g_rpc_uart, data + off, static_cast<int>(len - off));
    if (wrote > 0) {
      off += static_cast<size_t>(wrote);
      deadline = k_uptime_get() + 50;
    } else if (k_uptime_get() >= deadline) {
      // Fallback / host disconnected: don't spin forever.
      uart_poll_out(g_rpc_uart, data[off++]);
      deadline = k_uptime_get() + 50;
    } else {
      k_busy_wait(50);
    }
  }
}

class UartWriter final : public pw::stream::NonSeekableWriter {
 private:
  pw::Status DoWrite(pw::ConstByteSpan data) override {
    if (g_rpc_uart == nullptr || !device_is_ready(g_rpc_uart)) {
      return pw::Status::Unavailable();
    }
    WriteUartBulk(reinterpret_cast<const uint8_t*>(data.data()), data.size());
    return pw::OkStatus();
  }
};

UartWriter g_uart_writer;

pw::Status SendHdlcFrame(uint64_t address, pw::ConstByteSpan payload) {
  if (!g_in_panic) {
    k_mutex_lock(&g_tx_mutex, K_FOREVER);
  }
  const pw::Status status =
      pw::hdlc::WriteUIFrame(address, payload, g_uart_writer);
  if (!g_in_panic) {
    k_mutex_unlock(&g_tx_mutex);
  }
  return status;
}

// ---------------------------------------------------------------------------
// HDLC-framed Zephyr log backend (address = pw::hdlc::kDefaultLogAddress = 1)
// ---------------------------------------------------------------------------

uint8_t g_log_out_buf[256];
uint8_t g_log_line_buf[256];
size_t g_log_line_len = 0;

void FlushLogLine() {
  while (g_log_line_len > 0 &&
         (g_log_line_buf[g_log_line_len - 1] == '\r' ||
          g_log_line_buf[g_log_line_len - 1] == '\n')) {
    --g_log_line_len;
  }
  if (g_log_line_len > 0) {
    if (shell_mux_is_active()) {
      tdongle_uart_write_raw(g_log_line_buf, g_log_line_len);
      static const uint8_t kCrlf[2] = {'\r', '\n'};
      tdongle_uart_write_raw(kCrlf, sizeof(kCrlf));
    } else {
      SendHdlcFrame(
          pw::hdlc::kDefaultLogAddress,
          pw::as_bytes(pw::span(g_log_line_buf, g_log_line_len)))
          .IgnoreError();
    }
    g_log_line_len = 0;
  }
}

int HdlcLogCharOut(uint8_t* data, size_t length, void*) {
  for (size_t i = 0; i < length; ++i) {
    const uint8_t ch = data[i];
    if (ch == '\n') {
      FlushLogLine();
    } else {
      if (g_log_line_len >= sizeof(g_log_line_buf)) {
        FlushLogLine();
      }
      g_log_line_buf[g_log_line_len++] = ch;
    }
  }
  return static_cast<int>(length);
}

LOG_OUTPUT_DEFINE(g_hdlc_log_output,
                  HdlcLogCharOut,
                  g_log_out_buf,
                  sizeof(g_log_out_buf));

void HdlcLogProcess(const log_backend*, union log_msg_generic* msg) {
  const uint32_t flags = log_backend_std_get_flags() & ~LOG_OUTPUT_FLAG_COLORS;
  log_output_msg_process(&g_hdlc_log_output, &msg->log, flags);
  FlushLogLine();
}

void HdlcLogPanic(const log_backend*) {
  g_in_panic = true;
  log_backend_std_panic(&g_hdlc_log_output);
}

void HdlcLogDropped(const log_backend*, uint32_t cnt) {
  log_backend_std_dropped(&g_hdlc_log_output, cnt);
  FlushLogLine();
}

void HdlcLogInit(const log_backend*) {}

const log_backend_api g_hdlc_log_api = {
    .process = HdlcLogProcess,
    .dropped = IS_ENABLED(CONFIG_LOG_MODE_IMMEDIATE) ? nullptr : HdlcLogDropped,
    .panic = HdlcLogPanic,
    .init = HdlcLogInit,
};

// ---------------------------------------------------------------------------
// Bootloader reboot delayed work (lets RPC response flush before reset)
// ---------------------------------------------------------------------------

k_work_delayable g_bootrom_work;
k_work_delayable g_enter_shell_work;

extern "C" void tdongle_usb_restore_jtag_phy(void);

void BootromWorkHandler(k_work*) {
  tdongle_usb_restore_jtag_phy();
  REG_SET_BIT(RTC_CNTL_OPTION1_REG, RTC_CNTL_FORCE_DOWNLOAD_BOOT);
  sys_reboot(SYS_REBOOT_COLD);
}

void EnterShellWorkHandler(k_work*) { shell_mux_enter_shell(); }

// ---------------------------------------------------------------------------
// Pigweed RPC Channel & Service
// ---------------------------------------------------------------------------

constexpr uint32_t kDefaultChannelId = 1;
constexpr size_t kMaxTransmissionUnit =
    pw::hdlc::MaxEncodedFrameSize(pw::rpc::cfg::kEncodingBufferSizeBytes);

class LockedHdlcChannelOutput final : public pw::rpc::ChannelOutput {
 public:
  constexpr LockedHdlcChannelOutput() : ChannelOutput("HDLC-RPC") {}

  size_t MaximumTransmissionUnit() override {
    return pw::rpc::MaxSafePayloadSize(
        pw::hdlc::MaxSafePayloadSize(kMaxTransmissionUnit));
  }

  pw::Status Send(pw::ConstByteSpan buffer) override {
    return SendHdlcFrame(pw::hdlc::kDefaultRpcAddress, buffer);
  }
};

LockedHdlcChannelOutput g_channel_output;
pw::rpc::Channel g_channels[] = {
    pw::rpc::Channel::Create<kDefaultChannelId>(&g_channel_output)};
pw::rpc::Server g_rpc_server(g_channels);

class DongleService final
    : public tdongle::pw_rpc::nanopb::Dongle::Service<DongleService> {
 public:
  DongleService(tdongle::DongleState& state, const tdongle::Screen& screen)
      : state_(state), screen_(screen) {}

  pw::Status GetStatus(const tdongle_Empty&,
                       tdongle_StatusResponse& response) {
    const tdongle::DeviceSnapshot snap = state_.Snapshot();
    response.uptime_ms = static_cast<uint64_t>(k_uptime_get());
    response.boot_presses = snap.boot_presses;
    std::strncpy(response.ipv4, snap.ipv4, sizeof(response.ipv4) - 1);
    response.ipv4[sizeof(response.ipv4) - 1] = '\0';
    response.led_override = snap.led_override;
    response.led_r = snap.led_r;
    response.led_g = snap.led_g;
    response.led_b = snap.led_b;
    std::strncpy(response.display_message,
                 snap.display_message,
                 sizeof(response.display_message) - 1);
    response.display_message[sizeof(response.display_message) - 1] = '\0';
    response.active_view = static_cast<tdongle_DisplayView>(snap.active_view);
    response.pet_species = static_cast<tdongle_PetSpecies>(snap.pet_species);
    std::strncpy(response.pet_mood, snap.pet_mood, sizeof(response.pet_mood) - 1);
    response.pet_mood[sizeof(response.pet_mood) - 1] = '\0';
    response.sd_mounted = tdongle::IsSdMounted();
    response.sd_logging = tdongle::IsSdLogging();
    response.usb_drive_mode = tdongle::IsUsbDriveModeActive();
    return pw::OkStatus();
  }

  pw::Status SetLed(const tdongle_SetLedRequest& request, tdongle_Empty&) {
    const uint8_t r = static_cast<uint8_t>(std::min<uint32_t>(request.r, 255));
    const uint8_t g = static_cast<uint8_t>(std::min<uint32_t>(request.g, 255));
    const uint8_t b = static_cast<uint8_t>(std::min<uint32_t>(request.b, 255));
    state_.SetLed(request.override_enabled, r, g, b);
    PW_LOG_INFO("RPC SetLed: override=%d rgb=(%u,%u,%u)",
                request.override_enabled ? 1 : 0,
                unsigned(r),
                unsigned(g),
                unsigned(b));
    return pw::OkStatus();
  }

  pw::Status DisplayMessage(const tdongle_DisplayMessageRequest& request,
                            tdongle_Empty&) {
    state_.SetDisplayMessage(request.text);
    PW_LOG_INFO("RPC DisplayMessage: \"%s\"", request.text);
    return pw::OkStatus();
  }

  static void SyncHuntOverrideForView(tdongle::DisplayView view) {
    if (view == tdongle::DisplayView::kHuntWifi) {
      const auto h = tdongle::GetHuntWifiConfig();
      tdongle::SetDistanceHuntOverride(h.enabled, h.dist);
    } else if (view == tdongle::DisplayView::kHuntBle) {
      const auto h = tdongle::GetHuntBleConfig();
      tdongle::SetDistanceHuntOverride(h.enabled, h.dist);
    } else {
      tdongle::SetDistanceHuntOverride(false, tdongle::DistanceConfig{});
    }
  }

  pw::Status SetView(const tdongle_SetViewRequest& request, tdongle_Empty&) {
    const uint32_t v = static_cast<uint32_t>(request.view);
    if (v >= static_cast<uint32_t>(tdongle::DisplayView::kCount)) {
      return pw::Status::InvalidArgument();
    }
    const auto view = static_cast<tdongle::DisplayView>(v);
    state_.SetView(view);
    SyncHuntOverrideForView(view);
    PW_LOG_INFO("RPC SetView: %u", unsigned(v));
    return pw::OkStatus();
  }

  pw::Status SetPet(const tdongle_SetPetRequest& request, tdongle_Empty&) {
    if (request.species == tdongle_PetSpecies_PET_KITTEN) {
      state_.SetPetSpecies(tdongle::PetSpecies::kKitten);
    } else if (request.species == tdongle_PetSpecies_PET_PUPPY) {
      state_.SetPetSpecies(tdongle::PetSpecies::kPuppy);
    } else {
      return pw::Status::InvalidArgument();
    }
    if (request.boop) {
      state_.Boop();
    }
    PW_LOG_INFO("RPC SetPet: species=%u boop=%d",
                unsigned(request.species),
                request.boop ? 1 : 0);
    return pw::OkStatus();
  }

  pw::Status ExecShell(const tdongle_ExecShellRequest& request,
                       tdongle_ExecShellResponse& response) {
    const shell* sh = shell_backend_dummy_get_ptr();
    if (sh == nullptr) {
      return pw::Status::Unavailable();
    }
    shell_backend_dummy_clear_output(sh);
    response.exit_code = shell_execute_cmd(sh, request.command);

    size_t out_len = 0;
    const char* out = shell_backend_dummy_get_output(sh, &out_len);
    const size_t max_copy = sizeof(response.output) - 1;
    const size_t copy_len = std::min(out_len, max_copy);
    if (out != nullptr && copy_len > 0) {
      std::memcpy(response.output, out, copy_len);
    }
    response.output[copy_len] = '\0';
    response.truncated = out_len > max_copy;
    return pw::OkStatus();
  }

  pw::Status SetConsoleMode(const tdongle_SetConsoleModeRequest& request,
                            tdongle_Empty&) {
    if (request.mode == tdongle_ConsoleMode_CONSOLE_MODE_ZEPHYR_SHELL) {
      PW_LOG_INFO("RPC SetConsoleMode: switching to Zephyr shell in 60ms");
      k_work_reschedule(&g_enter_shell_work, K_MSEC(60));
      return pw::OkStatus();
    }
    if (request.mode == tdongle_ConsoleMode_CONSOLE_MODE_RPC) {
      shell_mux_enter_rpc();
      return pw::OkStatus();
    }
    return pw::Status::InvalidArgument();
  }

  void CaptureScreen(const tdongle_Empty&,
                     ServerWriter<tdongle_ScreenChunk>& writer) {
    if (!screen_.IsReady()) {
      writer.Finish(pw::Status::FailedPrecondition()).IgnoreError();
      return;
    }
    constexpr size_t kRowBytes =
        static_cast<size_t>(tdongle::Screen::kWidth) * sizeof(uint16_t);
    static tdongle_ScreenChunk chunk;
    for (int y = 0; y < tdongle::Screen::kHeight; ++y) {
      chunk = tdongle_ScreenChunk_init_zero;
      chunk.width = tdongle::Screen::kWidth;
      chunk.height = tdongle::Screen::kHeight;
      chunk.y_offset = static_cast<uint32_t>(y);
      chunk.rows = 1;
      if (!screen_.CopyRow(y, chunk.rgb565_be.bytes,
                           sizeof(chunk.rgb565_be.bytes))) {
        writer.Finish(pw::Status::Internal()).IgnoreError();
        return;
      }
      chunk.rgb565_be.size = static_cast<pb_size_t>(kRowBytes);
      if (!writer.Write(chunk).ok()) {
        return;
      }
    }
    writer.Finish(pw::OkStatus()).IgnoreError();
  }

  pw::Status RebootToBootloader(const tdongle_Empty&, tdongle_Empty&) {
    PW_LOG_WARN("RPC RebootToBootloader: entering ROM download mode in 150ms");
    k_work_reschedule(&g_bootrom_work, K_MSEC(150));
    return pw::OkStatus();
  }

 private:
  tdongle::DongleState& state_;
  const tdongle::Screen& screen_;
};

// Static scratch buffers for streaming RPCs (kept off the 4 KiB RPC stack).
tdongle::ApEntry g_rpc_aps[tdongle::kMaxAps];
tdongle::LanHostEntry g_rpc_lan_hosts[tdongle::kMaxLanHosts];
tdongle::BleDeviceEntry g_rpc_ble_devs[tdongle::kMaxBleDevices];

void CopyField(char* dst, size_t dst_len, const char* src) {
  std::strncpy(dst, src, dst_len - 1);
  dst[dst_len - 1] = '\0';
}

class RadioService final
    : public tdongle::pw_rpc::nanopb::Radio::Service<RadioService> {
 public:
  explicit RadioService(tdongle::DongleState& state) : state_(state) {}

  void ScanWifi(const tdongle_Empty&, ServerWriter<tdongle_ApInfo>& writer) {
    const int rc = tdongle::RunWifiScan();
    if (rc != 0) {
      writer.Finish(pw::Status::Internal()).IgnoreError();
      return;
    }
    state_.NotifyUpdated();

    const size_t n = tdongle::GetCachedAps(g_rpc_aps, tdongle::kMaxAps);
    for (size_t i = 0; i < n; ++i) {
      const tdongle::ApEntry& ap = g_rpc_aps[i];
      tdongle_ApInfo msg = tdongle_ApInfo_init_zero;
      CopyField(msg.ssid, sizeof(msg.ssid), ap.ssid);
      tdongle::FormatMac(ap.bssid, msg.bssid);
      msg.channel = ap.channel;
      msg.rssi = ap.rssi;
      CopyField(msg.security, sizeof(msg.security), ap.security);
      CopyField(msg.mfp, sizeof(msg.mfp), ap.mfp);
      msg.hidden = ap.hidden;
      if (!writer.Write(msg).ok()) {
        break;
      }
    }
    writer.Finish(pw::OkStatus()).IgnoreError();
  }

  pw::Status GetChannelReport(const tdongle_Empty&,
                              tdongle_ChannelReport& response) {
    if (!tdongle::HasScanCompleted()) {
      const int rc = tdongle::RunWifiScan();
      if (rc != 0) {
        return pw::Status::Internal();
      }
      state_.NotifyUpdated();
    }
    const tdongle::ChannelReportData rep = tdongle::GetChannelReport();
    response.channels_count = static_cast<pb_size_t>(tdongle::kNumChannels);
    for (size_t i = 0; i < tdongle::kNumChannels; ++i) {
      const tdongle::ChannelStatEntry& src = rep.channels[i];
      tdongle_ChannelStats& dst = response.channels[i];
      dst.channel = src.channel;
      dst.ap_count = src.ap_count;
      dst.overlapping_aps = src.overlapping_aps;
      dst.max_rssi = src.max_rssi;
      dst.overlap_score = src.overlap_score;
    }
    response.best_channel = rep.best_channel;
    response.total_aps = rep.total_aps;
    response.non_standard_aps = rep.non_standard_aps;
    return pw::OkStatus();
  }

  pw::Status GetLinkQuality(const tdongle_Empty&,
                            tdongle_LinkQuality& response) {
    const tdongle::LinkQualityData lq =
        tdongle::QueryLinkQuality(/*measure_gateway_rtt=*/true);
    response.connected = lq.connected;
    CopyField(response.ssid, sizeof(response.ssid), lq.ssid);
    CopyField(response.bssid, sizeof(response.bssid), lq.bssid);
    response.channel = lq.channel;
    response.rssi = lq.rssi;
    CopyField(response.link_mode, sizeof(response.link_mode), lq.link_mode);
    CopyField(response.security, sizeof(response.security), lq.security);
    CopyField(response.ipv4, sizeof(response.ipv4), lq.ipv4);
    CopyField(response.netmask, sizeof(response.netmask), lq.netmask);
    CopyField(response.gateway, sizeof(response.gateway), lq.gateway);
    response.gateway_rtt_ms = lq.gateway_rtt_ms;
    response.lan_hosts_known = lq.lan_hosts_known;
    return pw::OkStatus();
  }

  void ScanLan(const tdongle_Empty&, ServerWriter<tdongle_LanHost>& writer) {
    const int count = tdongle::RunLanScan(g_rpc_lan_hosts, tdongle::kMaxLanHosts);
    if (count == -ENETDOWN) {
      writer.Finish(pw::Status::FailedPrecondition()).IgnoreError();
      return;
    }
    if (count < 0) {
      writer.Finish(pw::Status::Internal()).IgnoreError();
      return;
    }
    state_.NotifyUpdated();

    for (int i = 0; i < count; ++i) {
      const tdongle::LanHostEntry& h = g_rpc_lan_hosts[i];
      tdongle_LanHost msg = tdongle_LanHost_init_zero;
      CopyField(msg.ip, sizeof(msg.ip), h.ip);
      CopyField(msg.mac, sizeof(msg.mac), h.mac);
      msg.is_gateway = h.is_gateway;
      msg.icmp_reply = h.icmp_reply;
      msg.rtt_ms = h.rtt_ms;
      if (!writer.Write(msg).ok()) {
        break;
      }
    }
    writer.Finish(pw::OkStatus()).IgnoreError();
  }

  void ScanBle(const tdongle_Empty&, ServerWriter<tdongle_BleDevice>& writer) {
    const int rc = tdongle::RunBleScan(3500);
    if (rc != 0) {
      writer.Finish(pw::Status::Unavailable()).IgnoreError();
      return;
    }
    state_.NotifyUpdated();

    const size_t n =
        tdongle::GetCachedBleDevices(g_rpc_ble_devs, tdongle::kMaxBleDevices);
    for (size_t i = 0; i < n; ++i) {
      const tdongle::BleDeviceEntry& d = g_rpc_ble_devs[i];
      tdongle_BleDevice msg = tdongle_BleDevice_init_zero;
      CopyField(msg.addr, sizeof(msg.addr), d.addr_str);
      CopyField(msg.addr_type, sizeof(msg.addr_type), d.addr_type_str);
      CopyField(msg.name, sizeof(msg.name), d.name);
      CopyField(msg.vendor, sizeof(msg.vendor), d.vendor);
      msg.company_id = d.company_id;
      msg.service_uuid16 = d.service_uuid16;
      msg.rssi = d.rssi;
      msg.packets = d.packets;
      msg.connectable = d.connectable;
      if (!writer.Write(msg).ok()) {
        break;
      }
    }
    writer.Finish(pw::OkStatus()).IgnoreError();
  }

  pw::Status SetDistanceConfig(const tdongle_DistanceConfigRequest& request,
                               tdongle_Empty&) {
    tdongle::DistanceTargetKind kind = tdongle::DistanceTargetKind::kAuto;
    if (request.target_kind == tdongle_DistanceTargetKind_DIST_TARGET_WIFI) {
      kind = tdongle::DistanceTargetKind::kWifi;
    } else if (request.target_kind == tdongle_DistanceTargetKind_DIST_TARGET_BLE) {
      kind = tdongle::DistanceTargetKind::kBle;
    }

    tdongle::DistanceEnv env = tdongle::DistanceEnv::kIndoor;
    if (request.env == tdongle_DistanceEnv_DIST_ENV_OPEN) {
      env = tdongle::DistanceEnv::kOpen;
    } else if (request.env == tdongle_DistanceEnv_DIST_ENV_DENSE) {
      env = tdongle::DistanceEnv::kDense;
    }

    const int8_t p1m =
        request.tx_power_1m_dbm == 0
            ? 0
            : static_cast<int8_t>(std::clamp<int32_t>(request.tx_power_1m_dbm, -90, -10));
    tdongle::SetDistanceConfig(kind, env, p1m, request.target);
    const auto view = state_.ActiveView();
    if (view != tdongle::DisplayView::kHuntWifi &&
        view != tdongle::DisplayView::kHuntBle) {
      tdongle::SetDistanceHuntOverride(false, tdongle::DistanceConfig{});
    }
    const auto link = tdongle::QueryLinkQuality(/*measure_gateway_rtt=*/false);
    tdongle::UpdateDistanceEstimator(link);
    state_.NotifyUpdated();
    PW_LOG_INFO("RPC SetDistanceConfig: kind=%u env=%s p1m=%d target=\"%s\"",
                unsigned(kind),
                tdongle::DistanceEnvName(env),
                int(p1m),
                request.target);
    return pw::OkStatus();
  }

  pw::Status GetDistanceEstimate(const tdongle_Empty&,
                                 tdongle_DistanceEstimate& response) {
    const auto link = tdongle::QueryLinkQuality(/*measure_gateway_rtt=*/false);
    tdongle::UpdateDistanceEstimator(link);
    const tdongle::DistanceSnapshot s = tdongle::GetDistanceSnapshot();
    response = tdongle_DistanceEstimate_init_zero;
    response.valid = s.valid;
    response.is_ble = s.is_ble;
    std::strncpy(response.target_label, s.target_label,
                 sizeof(response.target_label) - 1);
    std::strncpy(response.target_addr, s.target_addr,
                 sizeof(response.target_addr) - 1);
    response.rssi_raw = s.rssi_raw;
    response.rssi_ema_x10 = s.rssi_ema_x10;
    response.distance_cm = s.distance_cm;
    response.min_distance_cm = s.min_distance_cm;
    response.max_distance_cm = s.max_distance_cm;
    response.tx_power_1m_dbm = s.tx_power_1m_dbm;
    response.path_loss_n_x10 = s.path_loss_n_x10;
    std::strncpy(response.env, tdongle::DistanceEnvName(s.env),
                 sizeof(response.env) - 1);
    std::strncpy(response.zone, tdongle::DistanceZoneName(s.zone),
                 sizeof(response.zone) - 1);
    std::strncpy(response.trend, tdongle::DistanceTrendName(s.trend),
                 sizeof(response.trend) - 1);
    response.samples = s.samples;
    return pw::OkStatus();
  }

 private:
  tdongle::DongleState& state_;
};

void FillStorageInfo(const tdongle::StorageStatus& s,
                     tdongle_StorageInfo& out) {
  out = tdongle_StorageInfo_init_zero;
  out.mounted = s.mounted;
  out.total_mb = s.total_mb;
  out.free_mb = s.free_mb;
  out.logging_enabled = s.logging_enabled;
  out.log_interval_s = s.log_interval_s;
  std::strncpy(out.active_log_file, s.active_log_file,
               sizeof(out.active_log_file) - 1);
  out.log_entries = s.log_entries;
  out.screenshots_saved = s.screenshots_saved;
  std::strncpy(out.last_error, s.last_error, sizeof(out.last_error) - 1);
  out.usb_drive_mode = tdongle::IsUsbDriveModeActive();
}

class StorageService final
    : public tdongle::pw_rpc::nanopb::Storage::Service<StorageService> {
 public:
  StorageService(tdongle::DongleState& state, const tdongle::Screen& screen)
      : state_(state), screen_(screen) {}

  pw::Status GetInfo(const tdongle_Empty&, tdongle_StorageInfo& response) {
    FillStorageInfo(tdongle::GetStorageStatus(), response);
    return pw::OkStatus();
  }

  pw::Status Mount(const tdongle_Empty&, tdongle_StorageInfo& response) {
    if (tdongle::IsUsbDriveModeActive()) {
      FillStorageInfo(tdongle::GetStorageStatus(), response);
      std::strncpy(response.last_error, "In USB Drive Mode; exit first",
                   sizeof(response.last_error) - 1);
      return pw::Status::FailedPrecondition();
    }
    FillStorageInfo(tdongle::MountSdStorage(), response);
    state_.NotifyUpdated();
    return pw::OkStatus();
  }

  pw::Status Unmount(const tdongle_Empty&, tdongle_SdActionResponse& response) {
    const auto r = tdongle::UnmountSdStorage();
    response = tdongle_SdActionResponse_init_zero;
    response.ok = r.ok;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    state_.NotifyUpdated();
    return pw::OkStatus();
  }

  pw::Status SetLogging(const tdongle_SetLoggingRequest& request,
                        tdongle_StorageInfo& response) {
    if (tdongle::IsUsbDriveModeActive()) {
      return pw::Status::FailedPrecondition();
    }
    FillStorageInfo(
        tdongle::SetSdLogging(request.enabled, request.interval_s), response);
    state_.NotifyUpdated();
    return pw::OkStatus();
  }

  pw::Status LogSnapshotNow(const tdongle_Empty&,
                            tdongle_StorageInfo& response) {
    if (tdongle::IsUsbDriveModeActive()) {
      return pw::Status::FailedPrecondition();
    }
    const auto link = tdongle::QueryLinkQuality(/*measure_gateway_rtt=*/false);
    const int64_t uptime_s = k_uptime_get() / 1000;
    FillStorageInfo(tdongle::LogRfSnapshot(uptime_s, link), response);
    state_.NotifyUpdated();
    return pw::OkStatus();
  }

  pw::Status SaveScreenshot(const tdongle_Empty&,
                            tdongle_ScreenshotResponse& response) {
    if (tdongle::IsUsbDriveModeActive()) {
      response = tdongle_ScreenshotResponse_init_zero;
      response.ok = false;
      std::strncpy(response.error, "In USB Drive Mode; exit first",
                   sizeof(response.error) - 1);
      return pw::OkStatus();
    }
    const auto r = tdongle::SaveLcdScreenshot(screen_);
    response = tdongle_ScreenshotResponse_init_zero;
    response.ok = r.ok;
    std::strncpy(response.path, r.path, sizeof(response.path) - 1);
    response.size_bytes = r.size_bytes;
    std::strncpy(response.error, r.error, sizeof(response.error) - 1);
    return pw::OkStatus();
  }

  pw::Status SaveConfig(const tdongle_Empty&,
                        tdongle_SdActionResponse& response) {
    if (tdongle::IsUsbDriveModeActive()) {
      response = tdongle_SdActionResponse_init_zero;
      response.ok = false;
      std::strncpy(response.message, "In USB Drive Mode; exit first",
                   sizeof(response.message) - 1);
      return pw::OkStatus();
    }
    const auto r = tdongle::SaveSdConfig(state_);
    response = tdongle_SdActionResponse_init_zero;
    response.ok = r.ok;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  pw::Status LoadConfig(const tdongle_Empty&,
                        tdongle_SdActionResponse& response) {
    if (tdongle::IsUsbDriveModeActive()) {
      response = tdongle_SdActionResponse_init_zero;
      response.ok = false;
      std::strncpy(response.message, "In USB Drive Mode; exit first",
                   sizeof(response.message) - 1);
      return pw::OkStatus();
    }
    const auto r = tdongle::LoadSdConfig(state_);
    response = tdongle_SdActionResponse_init_zero;
    response.ok = r.ok;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    state_.NotifyUpdated();
    return pw::OkStatus();
  }

  void ListFiles(const tdongle_SdPathRequest& request,
                 ServerWriter<tdongle_SdFileEntry>& writer) {
    if (tdongle::IsUsbDriveModeActive()) {
      writer.Finish(pw::Status::FailedPrecondition()).IgnoreError();
      return;
    }
    const int rc = tdongle::ListSdDirectory(
        request.path, [&](const tdongle::SdFileItem& item) {
          tdongle_SdFileEntry msg = tdongle_SdFileEntry_init_zero;
          std::strncpy(msg.name, item.name, sizeof(msg.name) - 1);
          msg.is_dir = item.is_dir;
          msg.size_bytes = item.size_bytes;
          return writer.Write(msg).ok();
        });
    if (rc == -ENODEV) {
      writer.Finish(pw::Status::FailedPrecondition()).IgnoreError();
    } else if (rc == -EINVAL) {
      writer.Finish(pw::Status::InvalidArgument()).IgnoreError();
    } else if (rc != 0) {
      writer.Finish(pw::Status::NotFound()).IgnoreError();
    } else {
      writer.Finish(pw::OkStatus()).IgnoreError();
    }
  }

  void ReadFile(const tdongle_SdPathRequest& request,
                ServerWriter<tdongle_SdFileChunk>& writer) {
    if (tdongle::IsUsbDriveModeActive()) {
      writer.Finish(pw::Status::FailedPrecondition()).IgnoreError();
      return;
    }
    const int rc = tdongle::ReadSdFile(
        request.path,
        [&](uint32_t offset, const uint8_t* data, size_t len, bool eof) {
          tdongle_SdFileChunk msg = tdongle_SdFileChunk_init_zero;
          msg.offset = offset;
          msg.data.size = static_cast<pb_size_t>(
              std::min<size_t>(len, sizeof(msg.data.bytes)));
          if (msg.data.size > 0) {
            std::memcpy(msg.data.bytes, data, msg.data.size);
          }
          msg.eof = eof;
          return writer.Write(msg).ok();
        });
    if (rc == -ENODEV) {
      writer.Finish(pw::Status::FailedPrecondition()).IgnoreError();
    } else if (rc == -EINVAL) {
      writer.Finish(pw::Status::InvalidArgument()).IgnoreError();
    } else if (rc != 0) {
      writer.Finish(pw::Status::NotFound()).IgnoreError();
    } else {
      writer.Finish(pw::OkStatus()).IgnoreError();
    }
  }

  pw::Status WriteFileChunk(const tdongle_SdWriteChunkRequest& request,
                            tdongle_SdActionResponse& response) {
    if (tdongle::IsUsbDriveModeActive()) {
      response = tdongle_SdActionResponse_init_zero;
      response.ok = false;
      std::strncpy(response.message, "In USB Drive Mode; exit first",
                   sizeof(response.message) - 1);
      return pw::OkStatus();
    }
    const auto r = tdongle::WriteSdFileChunk(
        request.path, request.offset, request.data.bytes, request.data.size);
    response = tdongle_SdActionResponse_init_zero;
    response.ok = r.ok;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  void UploadFile(
      ServerReaderWriter<tdongle_SdUploadChunk, tdongle_SdUploadAck>& rw) {
    static constexpr uint32_t kWindowBytes = 1536;
    static constexpr uint32_t kAckIntervalBytes = 768;

    if (tdongle::IsUsbDriveModeActive()) {
      tdongle_SdUploadAck ack = tdongle_SdUploadAck_init_zero;
      ack.ok = false;
      std::strncpy(ack.message, "In USB Drive Mode; exit first",
                   sizeof(ack.message) - 1);
      rw.Write(ack).IgnoreError();
      rw.Finish(pw::Status::FailedPrecondition()).IgnoreError();
      return;
    }

    sd_upload_rw_ = std::move(rw);
    sd_upload_bytes_ = 0;
    sd_upload_acked_ = 0;

    sd_upload_rw_.set_on_next([this](const tdongle_SdUploadChunk& req) {
      if (req.offset == 0) {
        const auto br = tdongle::BeginSdUpload(req.path);
        if (!br.ok) {
          tdongle_SdUploadAck ack = tdongle_SdUploadAck_init_zero;
          ack.ok = false;
          ack.bytes_written = 0;
          ack.window_bytes = kWindowBytes;
          std::strncpy(ack.message, br.message, sizeof(ack.message) - 1);
          sd_upload_rw_.Write(ack).IgnoreError();
          sd_upload_rw_.Finish(pw::OkStatus()).IgnoreError();
          return;
        }
        sd_upload_bytes_ = 0;
        sd_upload_acked_ = 0;
      }

      if (req.data.size > 0) {
        const auto wr = tdongle::WriteSdUploadData(
            req.offset, req.data.bytes, req.data.size, &sd_upload_bytes_);
        if (!wr.ok) {
          tdongle_SdUploadAck ack = tdongle_SdUploadAck_init_zero;
          ack.ok = false;
          ack.bytes_written = sd_upload_bytes_;
          ack.window_bytes = kWindowBytes;
          std::strncpy(ack.message, wr.message, sizeof(ack.message) - 1);
          sd_upload_rw_.Write(ack).IgnoreError();
          sd_upload_rw_.Finish(pw::OkStatus()).IgnoreError();
          return;
        }
      }

      if (req.eof) {
        const auto fr = tdongle::FinishSdUpload(&sd_upload_bytes_);
        tdongle_SdUploadAck ack = tdongle_SdUploadAck_init_zero;
        ack.ok = fr.ok;
        ack.bytes_written = sd_upload_bytes_;
        ack.window_bytes = kWindowBytes;
        std::strncpy(ack.message, fr.message, sizeof(ack.message) - 1);
        sd_upload_rw_.Write(ack).IgnoreError();
        sd_upload_rw_.Finish(pw::OkStatus()).IgnoreError();
        return;
      }

      if (sd_upload_bytes_ - sd_upload_acked_ >= kAckIntervalBytes) {
        sd_upload_acked_ = sd_upload_bytes_;
        tdongle_SdUploadAck ack = tdongle_SdUploadAck_init_zero;
        ack.ok = true;
        ack.bytes_written = sd_upload_bytes_;
        ack.window_bytes = kWindowBytes;
        sd_upload_rw_.Write(ack).IgnoreError();
      }
    });

    sd_upload_rw_.set_on_error([](pw::Status) { tdongle::AbortSdUpload(); });
  }

  pw::Status DeleteFile(const tdongle_SdPathRequest& request,
                        tdongle_SdActionResponse& response) {
    if (tdongle::IsUsbDriveModeActive()) {
      response = tdongle_SdActionResponse_init_zero;
      response.ok = false;
      std::strncpy(response.message, "In USB Drive Mode; exit first",
                   sizeof(response.message) - 1);
      return pw::OkStatus();
    }
    const auto r = tdongle::DeleteSdFile(request.path);
    response = tdongle_SdActionResponse_init_zero;
    response.ok = r.ok;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  pw::Status FormatSd(const tdongle_SdFormatRequest& request,
                      tdongle_SdActionResponse& response) {
    response = tdongle_SdActionResponse_init_zero;
    if (tdongle::IsUsbDriveModeActive()) {
      response.ok = false;
      std::strncpy(response.message, "In USB Drive Mode; exit first",
                   sizeof(response.message) - 1);
      return pw::OkStatus();
    }
    if (!request.confirm) {
      response.ok = false;
      std::strncpy(response.message, "Refused: confirm=true required",
                   sizeof(response.message) - 1);
      return pw::OkStatus();
    }
    const uint32_t max_mb =
        (request.max_size_mb > 0) ? request.max_size_mb : 8192u;
    PW_LOG_WARN("RPC FormatSd: formatting microSD as FAT32 (max %u MiB)",
                unsigned(max_mb));
    const auto r = tdongle::FormatSdCardFat32(max_mb);
    response.ok = r.ok;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  pw::Status EnterUsbDriveMode(const tdongle_Empty&,
                               tdongle_SdActionResponse& response) {
    response = tdongle_SdActionResponse_init_zero;
    if (tdongle::IsUsbDriveModeActive()) {
      response.ok = true;
      std::strncpy(response.message, "Already in USB Drive Mode",
                   sizeof(response.message) - 1);
      return pw::OkStatus();
    }
    PW_LOG_WARN("RPC EnterUsbDriveMode: unmounting /SD: and rebooting to USB MSC");
    tdongle::ScheduleEnterUsbDriveMode();
    response.ok = true;
    std::strncpy(response.message, "Rebooting into USB Drive Mode...",
                 sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  pw::Status ExitUsbDriveMode(const tdongle_Empty&,
                              tdongle_SdActionResponse& response) {
    response = tdongle_SdActionResponse_init_zero;
    if (!tdongle::IsUsbDriveModeActive()) {
      response.ok = true;
      std::strncpy(response.message, "Already in RF Lab Mode",
                   sizeof(response.message) - 1);
      return pw::OkStatus();
    }
    PW_LOG_WARN("RPC ExitUsbDriveMode: disconnecting USB MSC and rebooting to RF Lab");
    tdongle::ScheduleExitUsbDriveMode();
    response.ok = true;
    std::strncpy(response.message, "Rebooting into RF Lab Mode...",
                 sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  pw::Status GetOtaInfo(const tdongle_Empty&, tdongle_OtaInfo& response) {
    const auto st = tdongle::GetOtaStatus();
    response = tdongle_OtaInfo_init_zero;
    response.mcuboot_enabled = st.mcuboot_enabled;
    response.confirmed = st.confirmed;
    response.slot1_max_bytes = st.slot1_max_bytes;
    response.in_progress = st.in_progress;
    response.bytes_written = st.bytes_written;
    response.total_bytes = st.total_bytes;
    std::strncpy(response.fw_version, st.fw_version,
                 sizeof(response.fw_version) - 1);
    return pw::OkStatus();
  }

  pw::Status ApplySdUpdate(const tdongle_SdPathRequest& request,
                           tdongle_OtaResponse& response) {
    response = tdongle_OtaResponse_init_zero;
    if (tdongle::IsUsbDriveModeActive()) {
      response.ok = false;
      std::strncpy(response.message, "In USB Drive Mode; exit first",
                   sizeof(response.message) - 1);
      return pw::OkStatus();
    }
    const auto r = tdongle::ApplySdFirmwareUpdate(request.path, nullptr);
    response.ok = r.ok;
    response.bytes_written = r.bytes_written;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  pw::Status OtaBegin(const tdongle_OtaBeginRequest& request,
                      tdongle_OtaResponse& response) {
    const auto r = tdongle::OtaStreamBegin(request.total_bytes);
    response = tdongle_OtaResponse_init_zero;
    response.ok = r.ok;
    response.bytes_written = r.bytes_written;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  pw::Status OtaWriteChunk(const tdongle_OtaChunkRequest& request,
                           tdongle_OtaResponse& response) {
    const auto r = tdongle::OtaStreamWriteChunk(
        request.offset, request.data.bytes, request.data.size);
    response = tdongle_OtaResponse_init_zero;
    response.ok = r.ok;
    response.bytes_written = r.bytes_written;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  void OtaUpload(
      ServerReaderWriter<tdongle_OtaChunkRequest, tdongle_OtaResponse>& rw) {
    static constexpr uint32_t kAckIntervalBytes = 768;

    ota_upload_rw_ = std::move(rw);
    ota_upload_acked_ = 0;

    ota_upload_rw_.set_on_next([this](const tdongle_OtaChunkRequest& req) {
      if (req.data.size > 0) {
        const auto r = tdongle::OtaStreamWriteChunk(
            req.offset, req.data.bytes, req.data.size);
        if (!r.ok) {
          tdongle_OtaResponse resp = tdongle_OtaResponse_init_zero;
          resp.ok = false;
          resp.bytes_written = r.bytes_written;
          std::strncpy(resp.message, r.message, sizeof(resp.message) - 1);
          ota_upload_rw_.Write(resp).IgnoreError();
          ota_upload_rw_.Finish(pw::OkStatus()).IgnoreError();
          return;
        }
        const auto st = tdongle::GetOtaStatus();
        if (st.total_bytes > 0 && r.bytes_written >= st.total_bytes) {
          tdongle_OtaResponse resp = tdongle_OtaResponse_init_zero;
          resp.ok = true;
          resp.bytes_written = r.bytes_written;
          std::strncpy(resp.message, "OTA stream complete",
                       sizeof(resp.message) - 1);
          ota_upload_rw_.Write(resp).IgnoreError();
          ota_upload_rw_.Finish(pw::OkStatus()).IgnoreError();
          return;
        }
        if (r.bytes_written - ota_upload_acked_ >= kAckIntervalBytes) {
          ota_upload_acked_ = r.bytes_written;
          tdongle_OtaResponse resp = tdongle_OtaResponse_init_zero;
          resp.ok = true;
          resp.bytes_written = r.bytes_written;
          ota_upload_rw_.Write(resp).IgnoreError();
        }
      } else {
        const auto st = tdongle::GetOtaStatus();
        tdongle_OtaResponse resp = tdongle_OtaResponse_init_zero;
        resp.ok = true;
        resp.bytes_written = st.bytes_written;
        std::strncpy(resp.message, "OTA stream complete",
                     sizeof(resp.message) - 1);
        ota_upload_rw_.Write(resp).IgnoreError();
        ota_upload_rw_.Finish(pw::OkStatus()).IgnoreError();
      }
    });

    ota_upload_rw_.set_on_error([](pw::Status) {
      // Leave session state for explicit OtaAbort / retry.
    });
  }

  pw::Status OtaFinish(const tdongle_OtaFinishRequest& request,
                       tdongle_OtaResponse& response) {
    const auto r = tdongle::OtaStreamFinish(request.reboot);
    response = tdongle_OtaResponse_init_zero;
    response.ok = r.ok;
    response.bytes_written = r.bytes_written;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    return pw::OkStatus();
  }

  pw::Status OtaAbort(const tdongle_Empty&, tdongle_OtaResponse& response) {
    const auto r = tdongle::OtaStreamAbort();
    response = tdongle_OtaResponse_init_zero;
    response.ok = r.ok;
    response.bytes_written = r.bytes_written;
    std::strncpy(response.message, r.message, sizeof(response.message) - 1);
    return pw::OkStatus();
  }

 private:
  tdongle::DongleState& state_;
  const tdongle::Screen& screen_;
  ServerReaderWriter<tdongle_SdUploadChunk, tdongle_SdUploadAck> sd_upload_rw_;
  uint32_t sd_upload_bytes_ = 0;
  uint32_t sd_upload_acked_ = 0;
  ServerReaderWriter<tdongle_OtaChunkRequest, tdongle_OtaResponse> ota_upload_rw_;
  uint32_t ota_upload_acked_ = 0;
};

// ---------------------------------------------------------------------------
// UART RX IRQ + Ring Buffer + RPC Worker Thread
// ---------------------------------------------------------------------------

RING_BUF_DECLARE(g_rx_ringbuf, 2560);
K_SEM_DEFINE(g_rx_sem, 0, 1);

constexpr size_t kDecoderBufferSize =
    pw::hdlc::Decoder::RequiredBufferSizeForFrameSize(kMaxTransmissionUnit);
std::array<std::byte, kDecoderBufferSize> g_decoder_buf;
pw::hdlc::Decoder g_decoder(g_decoder_buf);

K_THREAD_STACK_DEFINE(g_rpc_stack, 4096);
k_thread g_rpc_thread;

void UartRxIsr(const device* dev, void*) {
  uart_irq_update(dev);
  while (uart_irq_is_pending(dev)) {
    if (uart_irq_rx_ready(dev)) {
      uint8_t buf[64];
      const int n = uart_fifo_read(dev, buf, sizeof(buf));
      if (n > 0) {
        ring_buf_put(&g_rx_ringbuf, buf, static_cast<uint32_t>(n));
        k_sem_give(&g_rx_sem);
      }
    }
    uart_irq_update(dev);
  }
}

constexpr uint8_t kEscapeByte = 0x1D;  // Ctrl+]
constexpr int kRpcToShellEscapes = 3;
std::atomic<bool> g_decoder_reset_pending{false};

void RpcThreadEntry(void*, void*, void*) {
  uint8_t chunk[64];
  int escape_count = 0;

  while (true) {
    k_sem_take(&g_rx_sem, K_FOREVER);
    while (true) {
      const uint32_t n = ring_buf_get(&g_rx_ringbuf, chunk, sizeof(chunk));
      if (n == 0) {
        break;
      }
      for (uint32_t i = 0; i < n; ++i) {
        const uint8_t b = chunk[i];

        if (shell_mux_is_active()) {
          if (b == kEscapeByte) {
            escape_count = 0;
            shell_mux_enter_rpc();
          } else {
            shell_mux_push_rx(&b, 1);
          }
          continue;
        }

        if (g_decoder_reset_pending.exchange(false, std::memory_order_acq_rel)) {
          g_decoder.Clear();
          escape_count = 0;
        }

        if (b == kEscapeByte) {
          if (++escape_count >= kRpcToShellEscapes) {
            escape_count = 0;
            shell_mux_enter_shell();
            continue;
          }
        } else {
          escape_count = 0;
        }

        auto result = g_decoder.Process(static_cast<std::byte>(b));
        if (!result.ok()) {
          continue;
        }
        const pw::hdlc::Frame& frame = result.value();
        if (frame.address() == pw::hdlc::kDefaultRpcAddress) {
          g_rpc_server.ProcessPacket(frame.data()).IgnoreError();
        }
      }
    }
  }
}

}  // namespace

extern "C" {

void tdongle_uart_write_raw(const uint8_t* data, size_t len) {
  if (g_rpc_uart == nullptr || !device_is_ready(g_rpc_uart) ||
      data == nullptr || len == 0) {
    return;
  }
  if (!g_in_panic) {
    k_mutex_lock(&g_tx_mutex, K_FOREVER);
  }
  WriteUartBulk(data, len);
  if (!g_in_panic) {
    k_mutex_unlock(&g_tx_mutex);
  }
}

void tdongle_schedule_bootrom_reboot(void) {
  k_work_reschedule(&g_bootrom_work, K_MSEC(150));
}

void tdongle_on_mode_changed(bool shell_active) {
  if (!shell_active) {
    g_decoder_reset_pending.store(true, std::memory_order_release);
  }
}

}  // extern "C"

// Define the HDLC log backend at file scope (Zephyr linker section macro).
LOG_BACKEND_DEFINE(hdlc_log, g_hdlc_log_api, true);

namespace tdongle {

void StartRpcServer(DongleState& state,
                    const Screen& screen,
                    const device* uart_dev) {
  g_rpc_uart = (uart_dev != nullptr)
                   ? uart_dev
                   : DEVICE_DT_GET(DT_CHOSEN(zephyr_console));

  static DongleService dongle_service(state, screen);
  static RadioService radio_service(state);
  static StorageService storage_service(state, screen);
  g_rpc_server.RegisterService(dongle_service);
  g_rpc_server.RegisterService(radio_service);
  g_rpc_server.RegisterService(storage_service);
  k_work_init_delayable(&g_bootrom_work, BootromWorkHandler);
  k_work_init_delayable(&g_enter_shell_work, EnterShellWorkHandler);

  if (g_rpc_uart == nullptr || !device_is_ready(g_rpc_uart)) {
    PW_LOG_ERROR("RPC UART not ready");
    return;
  }

  uart_irq_callback_user_data_set(g_rpc_uart, UartRxIsr, nullptr);
  uart_irq_rx_enable(g_rpc_uart);

  // Drain any stale bytes already sitting in the 64-byte USB-Serial/JTAG RX
  // FIFO (e.g. sent by host while MCUboot was swapping) so the edge-triggered
  // RX IRQ can fire cleanly.
  uint8_t drain[64];
  while (uart_fifo_read(g_rpc_uart, drain, sizeof(drain)) > 0) {
  }

  k_thread_create(&g_rpc_thread,
                  g_rpc_stack,
                  K_THREAD_STACK_SIZEOF(g_rpc_stack),
                  RpcThreadEntry,
                  nullptr,
                  nullptr,
                  nullptr,
                  K_PRIO_PREEMPT(7),
                  0,
                  K_NO_WAIT);
  k_thread_name_set(&g_rpc_thread, "pw_rpc");
  PW_LOG_INFO("Pigweed HDLC RPC server started (addr=0x%02x)",
              unsigned(pw::hdlc::kDefaultRpcAddress));
}

}  // namespace tdongle
