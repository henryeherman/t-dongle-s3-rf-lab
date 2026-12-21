// Read-only Wi-Fi scanner, 2.4 GHz channel overlap analyzer, link-quality
// monitor, and polite LAN device/IP interrogator for the T-Dongle S3.
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>

namespace tdongle {

inline constexpr size_t kMaxAps = 48;
inline constexpr size_t kNumChannels = 13;  // 2.4 GHz channels 1..13
inline constexpr size_t kRssiHistorySize = 48;
inline constexpr size_t kMaxLanHosts = 64;
inline constexpr size_t kWaterfallHistory = 36;

struct WaterfallRow {
  uint16_t energy[kNumChannels] = {};
};

struct ApEntry {
  char ssid[33] = {};
  uint8_t bssid[6] = {};
  uint8_t channel = 0;
  int8_t rssi = -100;
  char security[24] = {};
  char mfp[12] = {};
  bool hidden = false;
};

struct ChannelStatEntry {
  uint8_t channel = 0;
  uint8_t ap_count = 0;
  uint8_t overlapping_aps = 0;
  int8_t max_rssi = -100;
  uint16_t overlap_score = 0;
};

struct ChannelReportData {
  std::array<ChannelStatEntry, kNumChannels> channels{};
  uint8_t best_channel = 1;
  uint16_t total_aps = 0;
  uint16_t non_standard_aps = 0;
  bool valid = false;
};

struct LinkQualityData {
  bool connected = false;
  char ssid[33] = {};
  char bssid[18] = {};
  uint8_t channel = 0;
  int8_t rssi = -100;
  char link_mode[24] = {};
  char security[24] = {};
  char ipv4[16] = {};
  char netmask[16] = {};
  char gateway[16] = {};
  int32_t gateway_rtt_ms = -1;
  uint32_t lan_hosts_known = 0;
};

struct LanHostEntry {
  uint32_t ip_host_order = 0;
  char ip[16] = {};
  char mac[18] = {};
  bool is_gateway = false;
  bool icmp_reply = false;
  int32_t rtt_ms = -1;
};

// Registers Wi-Fi scan event callbacks. Call once at startup.
void InitWifiAnalyzer();

// Runs a synchronous 2.4 GHz Wi-Fi scan and updates the cached AP & channel
// snapshots. Returns 0 on success or a negative errno.
int RunWifiScan(int32_t timeout_ms = 8000);

// Copies the latest cached AP list (sorted by strongest RSSI first).
size_t GetCachedAps(ApEntry* out, size_t max_entries);
bool HasScanCompleted();

// Returns the 2.4 GHz channel congestion / overlap report from the latest scan.
ChannelReportData GetChannelReport();

// Copies up to `max_rows` historical 2.4 GHz spectrum sweeps (index 0 = newest).
size_t GetWaterfallHistory(WaterfallRow* out, size_t max_rows);

// Queries live Wi-Fi link status, IP configuration, and (optionally) a single
// ICMP echo RTT to the default gateway.
LinkQualityData QueryLinkQuality(bool measure_gateway_rtt);

// Records and retrieves recent RSSI readings (dBm) for the LCD sparkline.
void RecordRssiSample(int8_t rssi);
size_t GetRssiHistory(int8_t* out, size_t max_samples);

// Politely sweeps the connected /24 subnet via ICMP + ARP cache inspection.
// Returns number of discovered hosts (>= 0), or -ENETDOWN if not connected.
int RunLanScan(LanHostEntry* out, size_t max_entries);

uint32_t GetLastLanHostCount();
bool IsWifiScanActive();
bool IsLanScanActive();
uint32_t GetUniqueBssidsSeen();

// Formats a 6-byte MAC address into "AA:BB:CC:DD:EE:FF".
void FormatMac(const uint8_t mac[6], char out[18]);

}  // namespace tdongle
