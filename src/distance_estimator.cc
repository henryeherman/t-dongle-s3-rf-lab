#define PW_LOG_MODULE_NAME "dist"

#include "distance_estimator.h"

#include <algorithm>
#include <array>
#include <cctype>
#include <cstring>

#include <zephyr/kernel.h>

#include "ble_scanner.h"

namespace tdongle {
namespace {

K_MUTEX_DEFINE(g_dist_mutex);

DistanceConfig g_cfg{};
bool g_hunt_override = false;
DistanceConfig g_hunt_cfg{};
DistanceSnapshot g_snap{};

bool g_has_ema = false;
int32_t g_fast_ema_x10 = -700;
int32_t g_slow_ema_x10 = -700;
char g_last_key[40] = {};
uint16_t g_handoffs = 0;
uint32_t g_last_handoff_ms = 0;

// 10^(k / 20) * 1000 for k = 0..20 (fixed-point LUT; <0.15% interpolation error).
constexpr std::array<uint16_t, 21> kPow10Frac = {
    1000, 1122, 1259, 1413, 1585, 1778, 1995, 2239, 2512, 2818, 3162,
    3548, 3981, 4467, 5012, 5623, 6310, 7079, 7943, 8913, 10000,
};

bool ContainsCaseInsensitive(std::string_view haystack,
                             std::string_view needle) {
  if (needle.empty()) {
    return true;
  }
  if (needle.size() > haystack.size()) {
    return false;
  }
  for (size_t i = 0; i + needle.size() <= haystack.size(); ++i) {
    bool match = true;
    for (size_t j = 0; j < needle.size(); ++j) {
      const auto a = static_cast<unsigned char>(haystack[i + j]);
      const auto b = static_cast<unsigned char>(needle[j]);
      if (std::tolower(a) != std::tolower(b)) {
        match = false;
        break;
      }
    }
    if (match) {
      return true;
    }
  }
  return false;
}

// Supports either a single filter or a comma-separated list of targets
// (e.g. "iBeacon 5:88,Room102,AA:BB:CC:DD:EE:FF") for multi-node Cell Finder.
bool MatchesAnyFilter(std::string_view haystack, std::string_view filter_list) {
  if (filter_list.empty()) {
    return true;
  }
  size_t pos = 0;
  bool any_token = false;
  while (pos <= filter_list.size()) {
    const size_t comma = filter_list.find(',', pos);
    std::string_view tok =
        (comma == std::string_view::npos)
            ? filter_list.substr(pos)
            : filter_list.substr(pos, comma - pos);
    while (!tok.empty() && std::isspace(static_cast<unsigned char>(tok.front()))) {
      tok.remove_prefix(1);
    }
    while (!tok.empty() && std::isspace(static_cast<unsigned char>(tok.back()))) {
      tok.remove_suffix(1);
    }
    if (!tok.empty()) {
      any_token = true;
      if (ContainsCaseInsensitive(haystack, tok)) {
        return true;
      }
    }
    if (comma == std::string_view::npos) {
      break;
    }
    pos = comma + 1;
  }
  return !any_token;
}

void CopyStr(char* dst, size_t dst_size, std::string_view src) {
  if (dst_size == 0) {
    return;
  }
  const size_t n = std::min(src.size(), dst_size - 1);
  if (n > 0) {
    std::memcpy(dst, src.data(), n);
  }
  dst[n] = '\0';
}

// Pure integer log-distance path-loss estimator:
//   d(m) = 10^((p1m - rssi) / (10 * n))
// Returns distance in centimeters, clamped to [20, 9990] (0.2 m .. 99.9 m).
uint16_t ComputeDistanceCm(int32_t rssi_x10, int32_t p1m_x10, int32_t n_x10) {
  const int32_t denom = 10 * std::max<int32_t>(n_x10, 10);
  int32_t x_milli = ((p1m_x10 - rssi_x10) * 1000) / denom;
  x_milli = std::clamp<int32_t>(x_milli, -1000, 2000);

  int32_t dec = x_milli / 1000;
  int32_t frac = x_milli % 1000;
  if (frac < 0) {
    frac += 1000;
    --dec;
  }

  const size_t idx = static_cast<size_t>(frac / 50);
  const int32_t rem = frac % 50;
  const int32_t v0 = kPow10Frac[idx];
  const int32_t v1 = kPow10Frac[idx + 1];
  const int32_t mantissa = v0 + ((v1 - v0) * rem) / 50;  // 1000..9999 (mm at dec=0)

  int32_t cm = 0;
  if (dec <= -1) {
    cm = mantissa / 100;
  } else if (dec == 0) {
    cm = mantissa / 10;
  } else if (dec == 1) {
    cm = mantissa;
  } else {
    cm = mantissa * 10;
  }
  return static_cast<uint16_t>(std::clamp<int32_t>(cm, 20, 9990));
}

DistanceZone ClassifyZone(uint16_t cm) {
  if (cm < 150) {
    return DistanceZone::kImmediate;
  }
  if (cm < 500) {
    return DistanceZone::kNear;
  }
  if (cm < 1500) {
    return DistanceZone::kMid;
  }
  return DistanceZone::kFar;
}

}  // namespace

const char* DistanceEnvName(DistanceEnv env) {
  switch (env) {
    case DistanceEnv::kOpen:
      return "open";
    case DistanceEnv::kDense:
      return "dense";
    case DistanceEnv::kIndoor:
    default:
      return "indoor";
  }
}

const char* DistanceZoneName(DistanceZone zone) {
  switch (zone) {
    case DistanceZone::kImmediate:
      return "immediate";
    case DistanceZone::kNear:
      return "near";
    case DistanceZone::kMid:
      return "mid";
    case DistanceZone::kFar:
      return "far";
    case DistanceZone::kUnknown:
    default:
      return "unknown";
  }
}

const char* DistanceTrendName(DistanceTrend trend) {
  switch (trend) {
    case DistanceTrend::kCloser:
      return "closer";
    case DistanceTrend::kFarther:
      return "farther";
    case DistanceTrend::kSteady:
    default:
      return "steady";
  }
}

uint8_t DistancePathLossNx10(DistanceEnv env) {
  switch (env) {
    case DistanceEnv::kOpen:
      return 20;  // n = 2.0
    case DistanceEnv::kDense:
      return 35;  // n = 3.5
    case DistanceEnv::kIndoor:
    default:
      return 27;  // n = 2.7
  }
}

void SetDistanceConfig(DistanceTargetKind kind,
                       DistanceEnv env,
                       int8_t tx_power_1m_dbm,
                       std::string_view target) {
  k_mutex_lock(&g_dist_mutex, K_FOREVER);
  const bool target_changed =
      (g_cfg.kind != kind) || (std::string_view(g_cfg.target) != target);
  g_cfg.kind = kind;
  g_cfg.env = env;
  g_cfg.tx_power_1m_dbm = tx_power_1m_dbm;
  CopyStr(g_cfg.target, sizeof(g_cfg.target), target);
  if (target_changed && !g_hunt_override) {
    g_has_ema = false;
    g_last_key[0] = '\0';
    g_handoffs = 0;
    g_last_handoff_ms = 0;
    g_snap = DistanceSnapshot{};
    g_snap.env = env;
    g_snap.config_kind = kind;
    g_snap.path_loss_n_x10 = DistancePathLossNx10(env);
  }
  k_mutex_unlock(&g_dist_mutex);
}

void SetDistanceHuntOverride(bool active, const DistanceConfig& hunt_cfg) {
  k_mutex_lock(&g_dist_mutex, K_FOREVER);
  const bool changed =
      (g_hunt_override != active) ||
      (active && (g_hunt_cfg.kind != hunt_cfg.kind ||
                  g_hunt_cfg.env != hunt_cfg.env ||
                  g_hunt_cfg.tx_power_1m_dbm != hunt_cfg.tx_power_1m_dbm ||
                  std::string_view(g_hunt_cfg.target) !=
                      std::string_view(hunt_cfg.target)));
  g_hunt_override = active;
  if (active) {
    g_hunt_cfg = hunt_cfg;
  }
  if (changed) {
    const DistanceConfig& eff = g_hunt_override ? g_hunt_cfg : g_cfg;
    g_has_ema = false;
    g_last_key[0] = '\0';
    g_handoffs = 0;
    g_last_handoff_ms = 0;
    g_snap = DistanceSnapshot{};
    g_snap.env = eff.env;
    g_snap.config_kind = eff.kind;
    g_snap.path_loss_n_x10 = DistancePathLossNx10(eff.env);
  }
  k_mutex_unlock(&g_dist_mutex);
}

DistanceConfig GetDistanceConfig() {
  k_mutex_lock(&g_dist_mutex, K_FOREVER);
  const DistanceConfig copy = g_cfg;
  k_mutex_unlock(&g_dist_mutex);
  return copy;
}

void UpdateDistanceEstimator(const LinkQualityData& link) {
  k_mutex_lock(&g_dist_mutex, K_FOREVER);
  const DistanceConfig cfg = g_hunt_override ? g_hunt_cfg : g_cfg;
  k_mutex_unlock(&g_dist_mutex);
  const std::string_view filter(cfg.target);

  bool found = false;
  bool is_ble = false;
  char label[33] = {};
  char addr[18] = {};
  int8_t raw_rssi = -100;
  int8_t default_p1m = -40;
  uint8_t matched_count = 0;

  if (cfg.kind == DistanceTargetKind::kBle) {
    static BleDeviceEntry devs[kMaxBleDevices];
    const size_t n = GetCachedBleDevices(devs, kMaxBleDevices);
    for (size_t i = 0; i < n; ++i) {
      const auto& d = devs[i];
      if (MatchesAnyFilter(d.name, filter) ||
          MatchesAnyFilter(d.vendor, filter) ||
          MatchesAnyFilter(d.addr_str, filter)) {
        if (matched_count < 255) {
          ++matched_count;
        }
        if (!found) {
          found = true;
          is_ble = true;
          if (d.name[0] != '\0') {
            CopyStr(label, sizeof(label), d.name);
          } else if (d.vendor[0] != '\0') {
            CopyStr(label, sizeof(label), d.vendor);
          } else {
            CopyStr(label, sizeof(label), std::string_view(d.addr_str).substr(9));
          }
          CopyStr(addr, sizeof(addr), d.addr_str);
          raw_rssi = d.rssi;
          default_p1m =
              d.has_tx_power
                  ? static_cast<int8_t>(std::clamp<int>(int(d.tx_power) - 41, -80, -30))
                  : -59;
        }
      }
    }
  } else {
    static ApEntry aps[kMaxAps];
    const size_t n = GetCachedAps(aps, kMaxAps);
    for (size_t i = 0; i < n; ++i) {
      const auto& ap = aps[i];
      char bssid_str[18] = {};
      FormatMac(ap.bssid, bssid_str);
      if (MatchesAnyFilter(ap.ssid, filter) ||
          MatchesAnyFilter(bssid_str, filter)) {
        if (matched_count < 255) {
          ++matched_count;
        }
        if (!found) {
          found = true;
          is_ble = false;
          CopyStr(label, sizeof(label),
                  ap.hidden ? std::string_view("<hidden>")
                            : std::string_view(ap.ssid));
          CopyStr(addr, sizeof(addr), bssid_str);
          raw_rssi = ap.rssi;
          default_p1m = -40;
        }
      }
    }
    const bool conn_matches =
        link.connected &&
        (cfg.kind == DistanceTargetKind::kAuto ||
         (!found && (MatchesAnyFilter(link.ssid, filter) ||
                     MatchesAnyFilter(link.bssid, filter))));
    if (conn_matches) {
      found = true;
      is_ble = false;
      if (matched_count == 0) {
        matched_count = 1;
      }
      CopyStr(label, sizeof(label), link.ssid);
      CopyStr(addr, sizeof(addr), link.bssid);
      raw_rssi = link.rssi;
      default_p1m = -40;
    }
  }

  k_mutex_lock(&g_dist_mutex, K_FOREVER);
  g_snap.env = cfg.env;
  g_snap.config_kind = cfg.kind;
  g_snap.path_loss_n_x10 = DistancePathLossNx10(cfg.env);
  g_snap.matched_count = matched_count;
  g_snap.handoff_count = g_handoffs;
  g_snap.last_handoff_ms = g_last_handoff_ms;
  if (!found) {
    g_snap.valid = false;
    k_mutex_unlock(&g_dist_mutex);
    return;
  }

  char key[40] = {};
  CopyStr(key, sizeof(key), addr[0] != '\0' ? std::string_view(addr)
                                            : std::string_view(label));
  const int32_t sample_x10 = static_cast<int32_t>(raw_rssi) * 10;
  if (!g_has_ema || std::strcmp(g_last_key, key) != 0) {
    if (g_has_ema && g_last_key[0] != '\0') {
      // Strongest matching node switched -> Cell/Mesh handoff!
      ++g_handoffs;
      g_last_handoff_ms = k_uptime_get_32();
    }
    g_fast_ema_x10 = sample_x10;
    g_slow_ema_x10 = sample_x10;
    g_has_ema = true;
    CopyStr(g_last_key, sizeof(g_last_key), key);
    g_snap.samples = 0;
  } else {
    g_fast_ema_x10 = (35 * sample_x10 + 65 * g_fast_ema_x10) / 100;
    g_slow_ema_x10 = (12 * sample_x10 + 88 * g_slow_ema_x10) / 100;
  }

  const int8_t p1m = (cfg.tx_power_1m_dbm != 0) ? cfg.tx_power_1m_dbm : default_p1m;
  const int32_t p1m_x10 = static_cast<int32_t>(p1m) * 10;
  const int32_t n_x10 = static_cast<int32_t>(DistancePathLossNx10(cfg.env));
  const uint16_t dist_cm = ComputeDistanceCm(g_fast_ema_x10, p1m_x10, n_x10);
  // Realistic +/- indoor multipath uncertainty band (+/-2.5 dB & +/-0.3 n).
  const uint16_t min_cm =
      ComputeDistanceCm(g_fast_ema_x10 + 25, p1m_x10, n_x10 + 3);
  const uint16_t max_cm =
      ComputeDistanceCm(g_fast_ema_x10 - 25, p1m_x10, std::max<int32_t>(18, n_x10 - 3));

  DistanceTrend trend = DistanceTrend::kSteady;
  if (g_snap.samples >= 2) {
    const int32_t delta_x10 = g_fast_ema_x10 - g_slow_ema_x10;
    if (delta_x10 >= 12) {
      trend = DistanceTrend::kCloser;
    } else if (delta_x10 <= -12) {
      trend = DistanceTrend::kFarther;
    }
  }

  g_snap.valid = true;
  g_snap.is_ble = is_ble;
  CopyStr(g_snap.target_label, sizeof(g_snap.target_label), label);
  CopyStr(g_snap.target_addr, sizeof(g_snap.target_addr), addr);
  g_snap.rssi_raw = raw_rssi;
  g_snap.rssi_ema_x10 = static_cast<int16_t>(g_fast_ema_x10);
  g_snap.distance_cm = dist_cm;
  g_snap.min_distance_cm = std::min(min_cm, dist_cm);
  g_snap.max_distance_cm = std::max(max_cm, dist_cm);
  g_snap.tx_power_1m_dbm = p1m;
  g_snap.path_loss_n_x10 = static_cast<uint8_t>(n_x10);
  g_snap.zone = ClassifyZone(dist_cm);
  g_snap.trend = trend;
  g_snap.matched_count = matched_count;
  g_snap.handoff_count = g_handoffs;
  g_snap.last_handoff_ms = g_last_handoff_ms;
  ++g_snap.samples;
  k_mutex_unlock(&g_dist_mutex);
}

DistanceSnapshot GetDistanceSnapshot() {
  k_mutex_lock(&g_dist_mutex, K_FOREVER);
  const DistanceSnapshot copy = g_snap;
  k_mutex_unlock(&g_dist_mutex);
  return copy;
}

}  // namespace tdongle
