#define PW_LOG_MODULE_NAME "radio"

#include "wifi_analyzer.h"

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <cstdio>
#include <cstring>

#include <zephyr/kernel.h>
#include <zephyr/net/icmp.h>
#include <zephyr/net/net_event.h>
#include <zephyr/net/net_if.h>
#include <zephyr/net/net_ip.h>
#include <zephyr/net/net_mgmt.h>
#include <zephyr/net/wifi.h>
#include <zephyr/net/wifi_mgmt.h>
#include <zephyr/sys/byteorder.h>

extern "C" {
#include "ethernet/arp.h"
}

#include "pw_log/log.h"

namespace tdongle {
namespace {

K_MUTEX_DEFINE(g_data_mutex);
K_MUTEX_DEFINE(g_scan_op_mutex);
K_SEM_DEFINE(g_scan_done_sem, 0, 1);

net_mgmt_event_callback g_wifi_cb;
bool g_initialized = false;

// Staging buffer populated during an active scan.
ApEntry g_stage_aps[kMaxAps];
size_t g_stage_count = 0;
std::atomic<bool> g_scan_active{false};
std::atomic<int> g_scan_status{0};

// Published scan & channel snapshots.
ApEntry g_aps[kMaxAps];
size_t g_ap_count = 0;
bool g_has_scanned = false;
ChannelReportData g_channel_report{};

// Rolling RSSI sparkline history.
int8_t g_rssi_hist[kRssiHistorySize];
size_t g_rssi_hist_count = 0;
size_t g_rssi_hist_head = 0;

// Rolling 2.4 GHz spectrum waterfall history (circular buffer).
WaterfallRow g_waterfall[kWaterfallHistory];
size_t g_waterfall_count = 0;
size_t g_waterfall_head = 0;  // Next write index.

std::atomic<uint32_t> g_lan_host_count{0};
std::atomic<bool> g_lan_scan_active{false};

// Passive session-unique BSSID log (up to 128 unique APs met this session).
constexpr size_t kMaxSeenBssids = 128;
uint8_t g_seen_bssids[kMaxSeenBssids][6];
size_t g_seen_bssid_count = 0;

void RecordSeenBssidLocked(const uint8_t bssid[6]) {
  for (size_t i = 0; i < g_seen_bssid_count; ++i) {
    if (std::memcmp(g_seen_bssids[i], bssid, 6) == 0) {
      return;
    }
  }
  if (g_seen_bssid_count < kMaxSeenBssids) {
    std::memcpy(g_seen_bssids[g_seen_bssid_count++], bssid, 6);
  }
}

void CopyStr(char* dst, size_t dst_size, const char* src) {
  if (dst_size == 0) {
    return;
  }
  if (src == nullptr) {
    dst[0] = '\0';
    return;
  }
  std::strncpy(dst, src, dst_size - 1);
  dst[dst_size - 1] = '\0';
}

ChannelReportData ComputeChannelsLocked() {
  ChannelReportData report{};
  report.valid = true;
  report.total_aps = static_cast<uint16_t>(g_ap_count);

  for (size_t i = 0; i < kNumChannels; ++i) {
    report.channels[i].channel = static_cast<uint8_t>(i + 1);
    report.channels[i].max_rssi = -100;
  }

  for (size_t a = 0; a < g_ap_count; ++a) {
    const ApEntry& ap = g_aps[a];
    if (ap.channel < 1 || ap.channel > kNumChannels) {
      continue;
    }
    if (ap.channel != 1 && ap.channel != 6 && ap.channel != 11) {
      ++report.non_standard_aps;
    }

    // Clamp RSSI to -95..-30 so signal power maps to 5..70 weight units.
    const int clamped = std::clamp<int>(ap.rssi, -95, -30);
    const int strength = clamped + 100;  // 5..70

    for (size_t i = 0; i < kNumChannels; ++i) {
      const int ch = static_cast<int>(i + 1);
      const int dist = std::abs(ch - static_cast<int>(ap.channel));
      if (dist > 3) {
        continue;
      }
      ChannelStatEntry& cs = report.channels[i];
      if (dist == 0) {
        ++cs.ap_count;
        if (ap.rssi > cs.max_rssi) {
          cs.max_rssi = ap.rssi;
        }
        cs.overlap_score =
            static_cast<uint16_t>(cs.overlap_score + strength);
      } else {
        ++cs.overlapping_aps;
        // 20 MHz Wi-Fi channels are 5 MHz apart (22 MHz wide): weight
        // adjacent channels by spectral overlap (75% / 50% / 25%).
        const int weighted = (strength * (4 - dist)) / 4;
        cs.overlap_score =
            static_cast<uint16_t>(cs.overlap_score + weighted);
      }
    }
  }

  // Recommend the cleanest of the three non-overlapping 2.4 GHz channels.
  constexpr std::array<uint8_t, 3> kPreferred = {1, 6, 11};
  uint8_t best_ch = 1;
  uint16_t best_score = 0xFFFF;
  for (uint8_t ch : kPreferred) {
    const uint16_t sc = report.channels[ch - 1].overlap_score;
    if (sc < best_score) {
      best_score = sc;
      best_ch = ch;
    }
  }
  report.best_channel = best_ch;
  return report;
}

void HandleScanResult(const wifi_scan_result* entry) {
  if (entry == nullptr || !g_scan_active.load(std::memory_order_acquire)) {
    return;
  }

  ApEntry ap{};
  const size_t ssid_len =
      std::min<size_t>(entry->ssid_length, sizeof(ap.ssid) - 1);
  if (ssid_len > 0) {
    std::memcpy(ap.ssid, entry->ssid, ssid_len);
    ap.ssid[ssid_len] = '\0';
    ap.hidden = false;
  } else {
    ap.ssid[0] = '\0';
    ap.hidden = true;
  }

  if (entry->mac_length >= 6) {
    std::memcpy(ap.bssid, entry->mac, 6);
  }
  ap.channel = entry->channel;
  ap.rssi = entry->rssi;
  CopyStr(ap.security, sizeof(ap.security), wifi_security_txt(entry->security));
  CopyStr(ap.mfp, sizeof(ap.mfp), wifi_mfp_txt(entry->mfp));

  k_mutex_lock(&g_data_mutex, K_FOREVER);
  RecordSeenBssidLocked(ap.bssid);
  // Deduplicate by BSSID if the same AP appears twice in one scan.
  bool updated = false;
  for (size_t i = 0; i < g_stage_count; ++i) {
    if (std::memcmp(g_stage_aps[i].bssid, ap.bssid, 6) == 0) {
      if (ap.rssi > g_stage_aps[i].rssi) {
        g_stage_aps[i] = ap;
      }
      updated = true;
      break;
    }
  }
  if (!updated && g_stage_count < kMaxAps) {
    g_stage_aps[g_stage_count++] = ap;
  }
  k_mutex_unlock(&g_data_mutex);
}

void WifiEventHandler(net_mgmt_event_callback* cb,
                      uint64_t mgmt_event,
                      net_if*) {
  if (mgmt_event == NET_EVENT_WIFI_SCAN_RESULT) {
    HandleScanResult(static_cast<const wifi_scan_result*>(cb->info));
  } else if (mgmt_event == NET_EVENT_WIFI_SCAN_DONE) {
    const auto* st = static_cast<const wifi_status*>(cb->info);
    g_scan_status.store(st != nullptr ? st->status : 0,
                        std::memory_order_release);
    if (g_scan_active.exchange(false, std::memory_order_acq_rel)) {
      k_mutex_lock(&g_data_mutex, K_FOREVER);
      g_ap_count = g_stage_count;
      if (g_ap_count > 0) {
        std::memcpy(g_aps, g_stage_aps, g_ap_count * sizeof(ApEntry));
        std::sort(g_aps, g_aps + g_ap_count,
                  [](const ApEntry& a, const ApEntry& b) {
                    return a.rssi > b.rssi;
                  });
      }
      g_has_scanned = true;
      g_channel_report = ComputeChannelsLocked();
      WaterfallRow row{};
      for (size_t i = 0; i < kNumChannels; ++i) {
        row.energy[i] = g_channel_report.channels[i].overlap_score;
      }
      g_waterfall[g_waterfall_head] = row;
      g_waterfall_head = (g_waterfall_head + 1) % kWaterfallHistory;
      if (g_waterfall_count < kWaterfallHistory) {
        ++g_waterfall_count;
      }
      k_mutex_unlock(&g_data_mutex);
      k_sem_give(&g_scan_done_sem);
    }
  }
}

// ---------------------------------------------------------------------------
// Single-host ICMPv4 ping (used for gateway RTT in QueryLinkQuality)
// ---------------------------------------------------------------------------

struct SinglePingCtx {
  k_sem done;
  int64_t start_ms;
  int32_t rtt_ms;
  uint16_t id;
};

net_verdict SinglePingHandler(net_icmp_ctx*,
                              net_pkt*,
                              net_icmp_ip_hdr*,
                              net_icmp_hdr*,
                              void* user_data) {
  auto* ctx = static_cast<SinglePingCtx*>(user_data);
  if (ctx != nullptr) {
    ctx->rtt_ms = static_cast<int32_t>(k_uptime_get() - ctx->start_ms);
    k_sem_give(&ctx->done);
  }
  return NET_OK;
}

int32_t PingIpv4Once(net_if* iface, const net_in_addr& target, int32_t timeout_ms) {
  if (target.s_addr == 0) {
    return -1;
  }
  SinglePingCtx pctx{};
  k_sem_init(&pctx.done, 0, 1);
  pctx.rtt_ms = -1;
  pctx.id = 0x5444;  // "TD"

  net_icmp_ctx icmp_ctx{};
  if (net_icmp_init_ctx(&icmp_ctx, NET_AF_INET, NET_ICMPV4_ECHO_REPLY, 0,
                        SinglePingHandler) != 0) {
    return -1;
  }

  net_sockaddr_in dst{};
  dst.sin_family = NET_AF_INET;
  dst.sin_addr = target;

  net_icmp_ping_params params{};
  params.identifier = pctx.id;
  params.sequence = 1;
  params.data_size = 16;

  pctx.start_ms = k_uptime_get();
  const int rc = net_icmp_send_echo_request(
      &icmp_ctx, iface, reinterpret_cast<net_sockaddr*>(&dst), &params, &pctx);
  if (rc == 0) {
    k_sem_take(&pctx.done, K_MSEC(timeout_ms));
  }
  net_icmp_cleanup_ctx(&icmp_ctx);
  return pctx.rtt_ms;
}

// ---------------------------------------------------------------------------
// Polite /24 LAN Sweep (ICMP echo + ARP cache readout)
// ---------------------------------------------------------------------------

struct LanSweepCtx {
  uint32_t base_ip_host;  // subnet base (e.g. 192.168.1.0) in host byte order
  int64_t sent_ms[256];
  int32_t rtt_ms[256];
  bool replied[256];
};

net_verdict LanSweepIcmpHandler(net_icmp_ctx*,
                                net_pkt*,
                                net_icmp_ip_hdr* ip_hdr,
                                net_icmp_hdr*,
                                void* user_data) {
  auto* ctx = static_cast<LanSweepCtx*>(user_data);
  if (ctx == nullptr || ip_hdr == nullptr || ip_hdr->ipv4 == nullptr) {
    return NET_CONTINUE;
  }
  uint32_t src_be = 0;
  std::memcpy(&src_be, ip_hdr->ipv4->src, sizeof(src_be));
  const uint32_t src_host = sys_be32_to_cpu(src_be);
  if ((src_host & 0xFFFFFF00u) == (ctx->base_ip_host & 0xFFFFFF00u)) {
    const uint8_t host_idx = static_cast<uint8_t>(src_host & 0xFFu);
    if (!ctx->replied[host_idx]) {
      ctx->replied[host_idx] = true;
      const int64_t elapsed = k_uptime_get() - ctx->sent_ms[host_idx];
      ctx->rtt_ms[host_idx] =
          elapsed >= 0 ? static_cast<int32_t>(elapsed) : 0;
    }
  }
  return NET_OK;
}

struct ArpCollectCtx {
  LanHostEntry* out;
  size_t max_entries;
  size_t count;
  uint32_t subnet_base;
  uint32_t gw_host;
  const LanSweepCtx* sweep;
};

void CollectArpEntry(arp_entry* entry, void* user_data) {
  auto* ctx = static_cast<ArpCollectCtx*>(user_data);
  if (ctx == nullptr || entry == nullptr || ctx->count >= ctx->max_entries) {
    return;
  }
  const uint32_t ip_host = sys_be32_to_cpu(entry->ip.s_addr);
  if ((ip_host & 0xFFFFFF00u) != (ctx->subnet_base & 0xFFFFFF00u)) {
    return;
  }
  // Skip incomplete (all-zero MAC) entries.
  bool any_mac = false;
  for (uint8_t b : entry->eth.addr) {
    if (b != 0) {
      any_mac = true;
      break;
    }
  }
  if (!any_mac) {
    return;
  }

  LanHostEntry& h = ctx->out[ctx->count++];
  h = LanHostEntry{};
  h.ip_host_order = ip_host;
  net_addr_ntop(NET_AF_INET, &entry->ip, h.ip, sizeof(h.ip));
  FormatMac(entry->eth.addr, h.mac);
  h.is_gateway = (ip_host == ctx->gw_host);
  const uint8_t idx = static_cast<uint8_t>(ip_host & 0xFFu);
  if (ctx->sweep != nullptr && ctx->sweep->replied[idx]) {
    h.icmp_reply = true;
    h.rtt_ms = ctx->sweep->rtt_ms[idx];
  }
}

}  // namespace

void FormatMac(const uint8_t mac[6], char out[18]) {
  std::snprintf(out,
                18,
                "%02X:%02X:%02X:%02X:%02X:%02X",
                mac[0],
                mac[1],
                mac[2],
                mac[3],
                mac[4],
                mac[5]);
}

void InitWifiAnalyzer() {
  if (g_initialized) {
    return;
  }
  net_mgmt_init_event_callback(
      &g_wifi_cb,
      WifiEventHandler,
      NET_EVENT_WIFI_SCAN_RESULT | NET_EVENT_WIFI_SCAN_DONE);
  net_mgmt_add_event_callback(&g_wifi_cb);
  g_initialized = true;
  PW_LOG_INFO("Wi-Fi analyzer initialized");
}

int RunWifiScan(int32_t timeout_ms) {
  net_if* iface = net_if_get_wifi_sta();
  if (iface == nullptr) {
    return -ENODEV;
  }

  k_mutex_lock(&g_scan_op_mutex, K_FOREVER);

  k_mutex_lock(&g_data_mutex, K_FOREVER);
  g_stage_count = 0;
  k_mutex_unlock(&g_data_mutex);

  k_sem_reset(&g_scan_done_sem);
  g_scan_status.store(0, std::memory_order_release);
  g_scan_active.store(true, std::memory_order_release);

  int rc = net_mgmt(NET_REQUEST_WIFI_SCAN, iface, nullptr, 0);
  if (rc != 0) {
    g_scan_active.store(false, std::memory_order_release);
    k_mutex_unlock(&g_scan_op_mutex);
    PW_LOG_WARN("Wi-Fi scan request failed: %d", rc);
    return rc;
  }

  if (k_sem_take(&g_scan_done_sem, K_MSEC(timeout_ms)) != 0) {
    g_scan_active.store(false, std::memory_order_release);
    k_mutex_unlock(&g_scan_op_mutex);
    PW_LOG_WARN("Wi-Fi scan timed out");
    return -ETIMEDOUT;
  }

  const int status = g_scan_status.load(std::memory_order_acquire);
  k_mutex_unlock(&g_scan_op_mutex);
  PW_LOG_INFO("Wi-Fi scan done: %u APs, best ch=%u",
              unsigned(g_ap_count),
              unsigned(g_channel_report.best_channel));
  return status == 0 ? 0 : -EIO;
}

size_t GetCachedAps(ApEntry* out, size_t max_entries) {
  if (out == nullptr || max_entries == 0) {
    return 0;
  }
  k_mutex_lock(&g_data_mutex, K_FOREVER);
  const size_t n = std::min(g_ap_count, max_entries);
  if (n > 0) {
    std::memcpy(out, g_aps, n * sizeof(ApEntry));
  }
  k_mutex_unlock(&g_data_mutex);
  return n;
}

bool HasScanCompleted() {
  k_mutex_lock(&g_data_mutex, K_FOREVER);
  const bool done = g_has_scanned;
  k_mutex_unlock(&g_data_mutex);
  return done;
}

ChannelReportData GetChannelReport() {
  k_mutex_lock(&g_data_mutex, K_FOREVER);
  const ChannelReportData copy = g_channel_report;
  k_mutex_unlock(&g_data_mutex);
  return copy;
}

size_t GetWaterfallHistory(WaterfallRow* out, size_t max_rows) {
  if (out == nullptr || max_rows == 0) {
    return 0;
  }
  k_mutex_lock(&g_data_mutex, K_FOREVER);
  const size_t n = std::min(g_waterfall_count, max_rows);
  for (size_t i = 0; i < n; ++i) {
    // Index 0 = most recent sweep, increasing i goes back in time.
    const size_t idx =
        (g_waterfall_head + kWaterfallHistory - 1 - i) % kWaterfallHistory;
    out[i] = g_waterfall[idx];
  }
  k_mutex_unlock(&g_data_mutex);
  return n;
}

LinkQualityData QueryLinkQuality(bool measure_gateway_rtt) {
  LinkQualityData data{};
  data.lan_hosts_known = g_lan_host_count.load(std::memory_order_relaxed);

  net_if* iface = net_if_get_wifi_sta();
  if (iface == nullptr) {
    return data;
  }

  wifi_iface_status st{};
  if (net_mgmt(NET_REQUEST_WIFI_IFACE_STATUS, iface, &st, sizeof(st)) == 0) {
    data.connected = (st.state >= WIFI_STATE_ASSOCIATED);
    if (data.connected) {
      const size_t len =
          std::min<size_t>(st.ssid_len, sizeof(data.ssid) - 1);
      std::memcpy(data.ssid, st.ssid, len);
      data.ssid[len] = '\0';
      FormatMac(reinterpret_cast<const uint8_t*>(st.bssid), data.bssid);
      data.channel = static_cast<uint8_t>(st.channel);
      data.rssi = static_cast<int8_t>(std::clamp(st.rssi, -120, 0));
      CopyStr(data.link_mode, sizeof(data.link_mode),
              wifi_link_mode_txt(st.link_mode));
      CopyStr(data.security, sizeof(data.security),
              wifi_security_txt(st.security));
    }
  }

  if (net_if_is_up(iface)) {
    const net_in_addr* addr =
        net_if_ipv4_get_global_addr(iface, NET_ADDR_PREFERRED);
    if (addr != nullptr) {
      net_addr_ntop(NET_AF_INET, addr, data.ipv4, sizeof(data.ipv4));
      const net_in_addr mask = net_if_ipv4_get_netmask_by_addr(iface, addr);
      if (mask.s_addr != 0) {
        net_addr_ntop(NET_AF_INET, &mask, data.netmask, sizeof(data.netmask));
      }
      const net_in_addr gw = net_if_ipv4_get_gw(iface);
      if (gw.s_addr != 0) {
        net_addr_ntop(NET_AF_INET, &gw, data.gateway, sizeof(data.gateway));
        if (measure_gateway_rtt) {
          data.gateway_rtt_ms = PingIpv4Once(iface, gw, 500);
        }
      }
    }
  }

  return data;
}

void RecordRssiSample(int8_t rssi) {
  k_mutex_lock(&g_data_mutex, K_FOREVER);
  g_rssi_hist[g_rssi_hist_head] = rssi;
  g_rssi_hist_head = (g_rssi_hist_head + 1) % kRssiHistorySize;
  if (g_rssi_hist_count < kRssiHistorySize) {
    ++g_rssi_hist_count;
  }
  k_mutex_unlock(&g_data_mutex);
}

size_t GetRssiHistory(int8_t* out, size_t max_samples) {
  if (out == nullptr || max_samples == 0) {
    return 0;
  }
  k_mutex_lock(&g_data_mutex, K_FOREVER);
  const size_t n = std::min(g_rssi_hist_count, max_samples);
  const size_t start =
      (g_rssi_hist_head + kRssiHistorySize - n) % kRssiHistorySize;
  for (size_t i = 0; i < n; ++i) {
    out[i] = g_rssi_hist[(start + i) % kRssiHistorySize];
  }
  k_mutex_unlock(&g_data_mutex);
  return n;
}

int RunLanScan(LanHostEntry* out, size_t max_entries) {
  if (out == nullptr || max_entries == 0) {
    return -EINVAL;
  }
  net_if* iface = net_if_get_wifi_sta();
  if (iface == nullptr || !net_if_is_up(iface)) {
    return -ENETDOWN;
  }
  const net_in_addr* my_addr =
      net_if_ipv4_get_global_addr(iface, NET_ADDR_PREFERRED);
  if (my_addr == nullptr || my_addr->s_addr == 0) {
    return -ENETDOWN;
  }

  const uint32_t my_ip_host = sys_be32_to_cpu(my_addr->s_addr);
  const net_in_addr mask = net_if_ipv4_get_netmask_by_addr(iface, my_addr);
  const uint32_t mask_host =
      mask.s_addr != 0 ? sys_be32_to_cpu(mask.s_addr) : 0xFFFFFF00u;
  // Cap the sweep to the local /24 block so it stays fast and polite.
  const uint32_t effective_mask = mask_host | 0xFFFFFF00u;
  const uint32_t base_host = my_ip_host & effective_mask;
  const uint32_t host_count = (~effective_mask) & 0xFFu;
  const uint32_t gw_host = sys_be32_to_cpu(net_if_ipv4_get_gw(iface).s_addr);

  // Static so the ~3.3 KiB sweep struct never lives on the RPC thread stack.
  static LanSweepCtx sweep;
  std::memset(&sweep, 0, sizeof(sweep));
  sweep.base_ip_host = base_host;

  g_lan_scan_active.store(true, std::memory_order_release);

  net_icmp_ctx icmp_ctx{};
  if (net_icmp_init_ctx(&icmp_ctx, NET_AF_INET, NET_ICMPV4_ECHO_REPLY, 0,
                        LanSweepIcmpHandler) != 0) {
    g_lan_scan_active.store(false, std::memory_order_release);
    return -EIO;
  }

  net_sockaddr_in dst{};
  dst.sin_family = NET_AF_INET;
  net_icmp_ping_params params{};
  params.identifier = 0x544C;  // "TL"
  params.data_size = 8;

  const uint32_t max_host = std::min<uint32_t>(host_count, 255u);
  for (uint32_t h = 1; h < max_host; ++h) {
    const uint32_t target_host = base_host + h;
    if (target_host == my_ip_host) {
      continue;
    }
    dst.sin_addr.s_addr = sys_cpu_to_be32(target_host);
    params.sequence = static_cast<uint16_t>(h);
    sweep.sent_ms[target_host & 0xFFu] = k_uptime_get();
    net_icmp_send_echo_request_no_wait(
        &icmp_ctx, iface, reinterpret_cast<net_sockaddr*>(&dst), &params, &sweep);
    // Pause briefly every 8 probes so ARP/TX buffers drain cleanly (~2.5s total).
    if ((h % 8u) == 0u) {
      k_msleep(65);
    }
  }

  // Wait briefly for late ARP / ICMP replies.
  k_msleep(350);
  net_icmp_cleanup_ctx(&icmp_ctx);
  g_lan_scan_active.store(false, std::memory_order_release);

  // Gather all resolved ARP entries (includes hosts blocking ICMP!).
  ArpCollectCtx collect{};
  collect.out = out;
  collect.max_entries = max_entries;
  collect.count = 0;
  collect.subnet_base = base_host;
  collect.gw_host = gw_host;
  collect.sweep = &sweep;
  net_arp_foreach(CollectArpEntry, &collect);

  // Also add any ICMP responder that may have been evicted from the ARP cache.
  for (uint32_t h = 1; h < max_host && collect.count < max_entries; ++h) {
    const uint32_t ip_host = base_host + h;
    const uint8_t idx = static_cast<uint8_t>(ip_host & 0xFFu);
    if (!sweep.replied[idx]) {
      continue;
    }
    bool present = false;
    for (size_t i = 0; i < collect.count; ++i) {
      if (out[i].ip_host_order == ip_host) {
        present = true;
        break;
      }
    }
    if (!present) {
      LanHostEntry& entry = out[collect.count++];
      entry = LanHostEntry{};
      entry.ip_host_order = ip_host;
      net_in_addr addr{};
      addr.s_addr = sys_cpu_to_be32(ip_host);
      net_addr_ntop(NET_AF_INET, &addr, entry.ip, sizeof(entry.ip));
      entry.is_gateway = (ip_host == gw_host);
      entry.icmp_reply = true;
      entry.rtt_ms = sweep.rtt_ms[idx];
    }
  }

  std::sort(out, out + collect.count,
            [](const LanHostEntry& a, const LanHostEntry& b) {
              return a.ip_host_order < b.ip_host_order;
            });

  g_lan_host_count.store(static_cast<uint32_t>(collect.count),
                         std::memory_order_relaxed);
  PW_LOG_INFO("LAN scan done: %u hosts found", unsigned(collect.count));
  return static_cast<int>(collect.count);
}

uint32_t GetLastLanHostCount() {
  return g_lan_host_count.load(std::memory_order_relaxed);
}

bool IsWifiScanActive() {
  return g_scan_active.load(std::memory_order_acquire);
}

bool IsLanScanActive() {
  return g_lan_scan_active.load(std::memory_order_acquire);
}

uint32_t GetUniqueBssidsSeen() {
  k_mutex_lock(&g_data_mutex, K_FOREVER);
  const uint32_t n = static_cast<uint32_t>(g_seen_bssid_count);
  k_mutex_unlock(&g_data_mutex);
  return n;
}

}  // namespace tdongle
